use std::f64::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    App,
    Action,
    Group,
    Clock,
    Battery,
    Separator,
    RunningWin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockPosition {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl DockPosition {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "top" => Self::Top,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Bottom,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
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
    pub position: DockPosition,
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
            position: DockPosition::Bottom,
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

    pub fn center_y(self) -> f64 {
        0.5 * (self.y1 + self.y2)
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
pub fn wave_item_max_zoom(item: &LayoutItem, max_zoom: f64, vertical: bool) -> f64 {
    if !vertical && item.kind == ItemKind::Clock {
        let aspect = item.aspect.max(1.0);
        1.0 + (max_zoom - 1.0).max(0.0) / aspect
    } else {
        max_zoom
    }
}

/// Factor de ajuste automático cuando hay muchos iconos respecto al alto/ancho disponible de la pantalla.
pub fn compute_fit_scale(items: &[LayoutItem], cfg: &LayoutConfig, main_span: f64) -> f64 {
    if items.is_empty() || main_span <= 120.0 {
        return 1.0;
    }
    let vertical = cfg.position.is_vertical();
    let n = items.len();
    let mut sum_ext = 0.0;
    for it in items {
        let ext = if vertical {
            cfg.base_icon_size
        } else {
            cfg.base_icon_size * it.aspect
        };
        sum_ext += ext;
    }
    let spacing_total = cfg.icon_spacing * (n.saturating_sub(1) as f64);
    let bg_scale = cfg.bg_scale.clamp(0.4, 1.5);
    let eff_pad = (cfg.pad_x * (0.75 + 0.25 * bg_scale)).floor().max(8.0);
    let chrome = eff_pad * 2.0 + cfg.base_icon_size * (cfg.max_zoom - 1.0) * 1.4 + 48.0;
    let rest_ext = sum_ext + spacing_total;
    if rest_ext + chrome <= main_span {
        1.0
    } else {
        let avail = (main_span - chrome).max(cfg.base_icon_size * 0.4);
        (avail / rest_ext.max(1.0)).clamp(0.32, 1.0)
    }
}

/// Radio efectivo armónico usado por la ola coseno en `dock_window.py`.
pub fn effective_wave_radius(cfg: &LayoutConfig, fit_scale: f64) -> f64 {
    let base_size = cfg.base_icon_size * fit_scale;
    let spacing = cfg.icon_spacing * fit_scale;
    let wave_radius = (cfg.wave_radius * fit_scale).max(24.0);
    let pitch = (base_size + spacing).max(24.0);
    let harmonic = (wave_radius / pitch).round().max(1.0);
    harmonic * pitch
}

/// Calcula los tamaños objetivo para la ola coseno a lo largo del eje principal (`X` o `Y`).
#[allow(clippy::too_many_arguments)]
pub fn calculate_wave(
    items: &[LayoutItem],
    cfg: &LayoutConfig,
    win_w: f64,
    win_h: f64,
    cursor_x: Option<f64>,
    cursor_y: Option<f64>,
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

    let vertical = cfg.position.is_vertical();
    let main_span = if vertical { win_h } else { win_w };
    let fit_scale = compute_fit_scale(items, cfg, main_span);
    let base_size = cfg.base_icon_size * fit_scale;
    let spacing = cfg.icon_spacing * fit_scale;

    if target_sizes.len() != n {
        target_sizes.resize(n, base_size);
    }

    let cursor_main = if vertical { cursor_y } else { cursor_x };
    let blend = hover_blend.clamp(0.0, 1.0);
    let Some(cx) = cursor_main.filter(|_| blend > 0.001) else {
        target_sizes.fill(base_size);
        return None;
    };

    let rest_extents: Vec<f64> = items
        .iter()
        .map(|it| {
            if vertical {
                base_size
            } else {
                base_size * it.aspect
            }
        })
        .collect();
    let rest_total_span: f64 =
        rest_extents.iter().sum::<f64>() + spacing * (n.saturating_sub(1) as f64);
    let mut rest_pos = (main_span - rest_total_span) * 0.5;
    let eff_radius = effective_wave_radius(cfg, fit_scale);

    let mut closest_idx: Option<usize> = None;
    let mut min_dist = f64::INFINITY;

    for (i, item) in items.iter().enumerate() {
        let re = rest_extents[i];
        let rest_center = rest_pos + re * 0.5;
        rest_pos += re + spacing;

        let dist = (cx - rest_center).abs();
        if dist < eff_radius {
            let u = dist / eff_radius;
            let factor = 0.5 * (1.0 + (PI * u).cos());
            let it_zoom = wave_item_max_zoom(item, cfg.max_zoom, vertical);
            target_sizes[i] = base_size * (1.0 + (it_zoom - 1.0) * factor * blend);
        } else {
            target_sizes[i] = base_size;
        }

        let hit_center = prev_item_rects
            .get(i)
            .map(|r| if vertical { r.center_y() } else { r.center_x() })
            .unwrap_or(rest_center);
        let hit_dist = (cx - hit_center).abs();
        if hit_dist < min_dist {
            min_dist = hit_dist;
            closest_idx = Some(i);
        }
    }

    if mouse_inside && blend > 0.05 {
        if let Some(idx) = closest_idx {
            let closest_ext = rest_extents[idx];
            if min_dist < (closest_ext * cfg.max_zoom * 0.65) {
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
    pub wave_cursor_main: Option<f64>,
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
            wave_cursor_main: None,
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
        win_h: f64,
        dt_raw: f64,
        mouse_inside: bool,
        cursor_local_x: Option<f64>,
        cursor_local_y: Option<f64>,
        pill_hovered: bool,
    ) -> (bool, bool) {
        let dt = dt_raw.clamp(0.004, 0.04);
        let n = items.len();
        let vertical = cfg.position.is_vertical();
        let main_span = if vertical { win_h } else { win_w };
        let fit_scale = compute_fit_scale(items, cfg, main_span);
        let base_size = cfg.base_icon_size * fit_scale;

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

        let raw_cursor_main = if vertical {
            cursor_local_y
        } else {
            cursor_local_x
        };
        let prev_blend = self.wave_hover_blend;
        if mouse_inside {
            if let Some(raw_cm) = raw_cursor_main {
                match self.wave_cursor_main {
                    None => self.wave_cursor_main = Some(raw_cm),
                    Some(prev_cm) if (raw_cm - prev_cm).abs() > 0.35 => {
                        let alpha_cur = 1.0 - (-20.0 * dt).exp();
                        self.wave_cursor_main = Some(prev_cm + (raw_cm - prev_cm) * alpha_cur);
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
                self.wave_cursor_main = None;
            }
        }

        let prev_hovered = self.hovered_index;
        let (cx_arg, cy_arg) = if vertical {
            (cursor_local_x, self.wave_cursor_main)
        } else {
            (self.wave_cursor_main, cursor_local_y)
        };
        self.hovered_index = calculate_wave(
            items,
            cfg,
            win_w,
            win_h,
            cx_arg,
            cy_arg,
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
            && raw_cursor_main
                .zip(self.wave_cursor_main)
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

        let vertical = cfg.position.is_vertical();
        let main_span = if vertical { win_h } else { win_w };
        let fit_scale = compute_fit_scale(items, cfg, main_span);
        let base_size = cfg.base_icon_size * fit_scale;
        let spacing = cfg.icon_spacing * fit_scale;
        let bg_scale = cfg.bg_scale.clamp(0.4, 1.5);
        let bg_tilt = cfg.bg_tilt.clamp(0.0, 40.0);
        let eff_pad_main = (cfg.pad_x * (0.75 + 0.25 * bg_scale)).floor().max(8.0);

        let eff_radius = effective_wave_radius(cfg, fit_scale);

        if !vertical {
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

            let wave_extra =
                compute_wave_extra(&rest_widths, items, cfg, spacing, eff_radius, false);
            let pill_content_w = rest_content_w + wave_extra * self.pill_hover_blend;
            let dock_pill_h = ((base_size + cfg.pad_y * 2.0) * bg_scale).round().max(18.0);
            let tilt_inset = if bg_tilt > 0.0 {
                ((dock_pill_h * 0.72).min(pill_content_w * 0.16) * (bg_tilt / 40.0)).round()
            } else {
                0.0
            };
            let dock_pill_w = (pill_content_w + eff_pad_main * 2.0 + tilt_inset * 2.0).round();

            let pill_x1 = ((win_w - dock_pill_w) * 0.5).round();
            let pill_x2 = pill_x1 + dock_pill_w;
            let (pill_y1, pill_y2) = if cfg.position == DockPosition::Top {
                (0.0, dock_pill_h)
            } else {
                (win_h - dock_pill_h, win_h)
            };

            let mut f_cur_x = compute_main_cursor_start(
                win_w,
                pill_content_w,
                total_content_w,
                rest_content_w,
                eff_radius,
                self.wave_cursor_main,
                self.wave_hover_blend,
            );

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
                    let item_y = if cfg.position == DockPosition::Top {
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
        } else {
            // Orientación vertical (Left / Right)
            let f_heights: Vec<f64> = (0..n)
                .map(|i| self.current_sizes.get(i).copied().unwrap_or(base_size))
                .collect();
            let total_content_h: f64 =
                f_heights.iter().sum::<f64>() + spacing * (n.saturating_sub(1) as f64);

            let rest_heights = vec![base_size; n];
            let rest_content_h: f64 =
                rest_heights.iter().sum::<f64>() + spacing * (n.saturating_sub(1) as f64);

            let wave_extra =
                compute_wave_extra(&rest_heights, items, cfg, spacing, eff_radius, true);
            let pill_content_h = rest_content_h + wave_extra * self.pill_hover_blend;
            let max_aspect = items
                .iter()
                .map(|it| it.aspect.clamp(1.0, 1.5))
                .fold(1.0f64, f64::max);
            let dock_pill_w = ((base_size * max_aspect + cfg.pad_y * 2.0) * bg_scale)
                .round()
                .max(24.0);
            let dock_pill_h = (pill_content_h + eff_pad_main * 2.0).round();

            let pill_y1 = ((win_h - dock_pill_h) * 0.5).round();
            let pill_y2 = pill_y1 + dock_pill_h;
            let (pill_x1, pill_x2) = if cfg.position == DockPosition::Left {
                (0.0, dock_pill_w)
            } else {
                (win_w - dock_pill_w, win_w)
            };

            let mut f_cur_y = compute_main_cursor_start(
                win_h,
                pill_content_h,
                total_content_h,
                rest_content_h,
                eff_radius,
                self.wave_cursor_main,
                self.wave_hover_blend,
            );

            let rest_pad_h = ((dock_pill_w - base_size) * 0.5).floor().max(4.0);
            let baseline_left = pill_x1 + rest_pad_h;
            let baseline_right = pill_x2 - rest_pad_h;

            let mut item_rects = Vec::with_capacity(n);
            for (i, item) in items.iter().enumerate() {
                let mut f_size = f_heights[i];
                if (f_size - base_size).abs() < 0.25 {
                    f_size = base_size;
                }
                if item.kind == ItemKind::Separator {
                    item_rects.push(RectF {
                        x1: pill_x1,
                        y1: f_cur_y,
                        x2: pill_x2,
                        y2: f_cur_y + f_size,
                    });
                } else {
                    let f_item_w = if item.kind == ItemKind::Clock {
                        f_size * item.aspect.clamp(1.0, 1.5)
                    } else {
                        f_size
                    };
                    let item_x = if cfg.position == DockPosition::Left {
                        baseline_left.min((win_w - f_item_w - 2.0).max(0.0))
                    } else {
                        (baseline_right - f_item_w).max(2.0)
                    };
                    item_rects.push(RectF {
                        x1: item_x,
                        y1: f_cur_y,
                        x2: item_x + f_item_w,
                        y2: f_cur_y + f_size,
                    });
                }
                f_cur_y += f_size + spacing;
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
}

fn compute_wave_extra(
    rest_extents: &[f64],
    items: &[LayoutItem],
    cfg: &LayoutConfig,
    spacing: f64,
    eff_radius: f64,
    vertical: bool,
) -> f64 {
    let mut rest_centers = Vec::with_capacity(rest_extents.len());
    let mut rpos = 0.0;
    for &e in rest_extents {
        rest_centers.push(rpos + e * 0.5);
        rpos += e + spacing;
    }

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
                let it_zoom = wave_item_max_zoom(&items[i], cfg.max_zoom, vertical);
                extra += rest_extents[i] * (it_zoom - 1.0) * factor;
            }
        }
        if extra > wave_extra {
            wave_extra = extra;
        }
    }
    wave_extra
}

fn compute_main_cursor_start(
    main_span: f64,
    pill_content: f64,
    total_content: f64,
    rest_content: f64,
    eff_radius: f64,
    wave_cursor: Option<f64>,
    wave_hover_blend: f64,
) -> f64 {
    let pill_start = (main_span - pill_content) * 0.5;
    let slack = pill_content - total_content;
    if let Some(wave_cm) = wave_cursor.filter(|_| wave_hover_blend > 0.001 && slack > 0.0) {
        let rest_start = (main_span - rest_content) * 0.5;
        let rest_end = rest_start + rest_content;
        let left_missing = ((rest_start + eff_radius) - wave_cm).max(0.0);
        let right_missing = (wave_cm - (rest_end - eff_radius)).max(0.0);
        let tot_missing = left_missing + right_missing;
        let left_frac = if tot_missing > 1e-3 {
            left_missing / tot_missing
        } else {
            0.5
        };
        pill_start + slack * left_frac
    } else {
        (main_span - total_content) * 0.5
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
        let center_x = win_w * 0.5;
        let mut targets = Vec::new();
        let hovered = calculate_wave(
            &items,
            &cfg,
            win_w,
            260.0,
            Some(center_x),
            None,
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
            260.0,
            Some(10.0),
            None,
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
            260.0,
            Some(win_w * 0.5),
            None,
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
        let z = wave_item_max_zoom(&clock, 1.85, false);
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

    #[test]
    fn vertical_left_and_right_dock_positions_work() {
        let items = sample_items();
        let cfg_left = LayoutConfig {
            position: DockPosition::Left,
            base_icon_size: 48.0,
            ..Default::default()
        };
        let mut anim_l = WaveAnimator::new(items.len(), 48.0);
        let fl = anim_l.compute_frame(&items, &cfg_left, 220.0, 1080.0);
        assert_eq!(fl.pill.x1, 0.0);
        assert!(fl.pill.height() > fl.pill.width());
        assert!(fl.item_rects[1].y1 > fl.item_rects[0].y1);

        let cfg_right = LayoutConfig {
            position: DockPosition::Right,
            base_icon_size: 48.0,
            ..Default::default()
        };
        let mut anim_r = WaveAnimator::new(items.len(), 48.0);
        let fr = anim_r.compute_frame(&items, &cfg_right, 220.0, 1080.0);
        assert_eq!(fr.pill.x2, 220.0);
        assert!(fr.item_rects[0].x1 > 100.0);
    }

    #[test]
    fn auto_fit_clamps_many_items_inside_screen() {
        let items = vec![
            LayoutItem {
                kind: ItemKind::App,
                aspect: 1.0,
            };
            25
        ];
        let cfg = LayoutConfig {
            position: DockPosition::Left,
            base_icon_size: 80.0,
            ..Default::default()
        };
        let mut anim = WaveAnimator::new(items.len(), 80.0);
        let f = anim.compute_frame(&items, &cfg, 220.0, 1000.0);
        assert!(f.pill.height() < 1000.0);
        assert!(compute_fit_scale(&items, &cfg, 1000.0) < 1.0);
    }
}
