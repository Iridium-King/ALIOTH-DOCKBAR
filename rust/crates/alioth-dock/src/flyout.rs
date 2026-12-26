use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::icons::{draw_action_vector_icon, GroupChildEntry};
use crate::launch::{open_file_location, shell_exec};
use crate::layout::ItemKind;
use crate::menu::{prompt_text_modal, show_dock_menu, MenuEntry, MenuTheme};
use crate::settings_server;
use alioth_core::config::Config;
use serde_json::Value;
use std::ffi::c_void;
use std::path::Path;
use std::time::{Duration, Instant};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_GRADIENT_STOP, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1LinearGradientBrush, ID2D1PathGeometry, ID2D1RenderTarget, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BRUSH_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_GAMMA_2_2, D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, LoadCursorW,
    RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, CS_HREDRAW,
    CS_VREDRAW, GWLP_USERDATA, HICON, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_CREATE, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCCREATE, WM_PAINT, WM_RBUTTONUP, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::{Matrix3x2, Vector2};

const WM_MOUSELEAVE: u32 = 0x02A3;
pub const TIMER_GROUP_HOVER_ID: usize = 3;
pub const TIMER_FLYOUT_WATCH_ID: usize = 4;

const SHADOW_M: i32 = 16;
const CARET: i32 = 10;
const CARD_R: f32 = 18.0;
const PAD_X: i32 = 14;
const PAD_TOP: i32 = 14;
const FOOTER_H: i32 = 38;
const PAD_BOTTOM: i32 = 10;
const LONG_PRESS_SECS: f64 = 0.42;

const CMD_FLY_OPEN_CHILD: usize = 2001;
const CMD_FLY_ADMIN_CHILD: usize = 2002;
const CMD_FLY_OPEN_LOC: usize = 2003;
const CMD_FLY_PICK_CHILD_ICON: usize = 2004;
const CMD_FLY_EXTRACT_CHILD: usize = 2005;
const CMD_FLY_REMOVE_CHILD: usize = 2006;
const CMD_FLY_PICK_GROUP_ICON: usize = 2010;
const CMD_FLY_UNGROUP: usize = 2011;
const CMD_FLY_CLOSE: usize = 2012;
const CMD_FLY_PICK_CHILD_FILE: usize = 2020;
const CMD_FLY_RESTORE_CHILD: usize = 2021;
const CMD_FLY_PICK_GROUP_FILE: usize = 2022;
const CMD_FLY_RESTORE_GROUP: usize = 2023;
const CMD_FLY_RENAME_CHILD: usize = 2024;
const CMD_FLY_RENAME_GROUP: usize = 2025;
const CMD_FLY_ADD_FILE: usize = 2026;
const CMD_FLY_SHARE_COPY: usize = 2027;
const CMD_FLY_SHARE_MAIL: usize = 2028;
const CMD_FLY_SHARE_PROPS: usize = 2029;
const CMD_FLY_OP_BASE: usize = 2100;
const CMD_FLY_ANIM_BASE: usize = 2120;
const CMD_FLY_SPD_BASE: usize = 2140;
const CMD_FLY_WINACT_BASE: usize = 2200;

const FLY_OPACITIES: &[(&str, f64)] = &[
    ("Muy Transparente (20%)", 0.20),
    ("Cristal Suave (50%)", 0.50),
    ("Equilibrado (75%)", 0.75),
    ("Estándar (92%)", 0.92),
    ("Sólido (100%)", 1.00),
];
const FLY_ANIMS: &[(&str, &str)] = &[
    ("elevacion", "Elevación Seda (Ultra Fluida)"),
    ("despliegue", "Despliegue Elástico"),
    ("rebote_suave", "Rebote Elástico"),
    ("zoom_suave", "Zoom Pop"),
    ("cascada", "Cascada de Iconos"),
    ("cortina", "Cortina Desplegable"),
    ("energia", "Destello Cristal"),
    ("pulso_borde", "Pulso Luminoso"),
    ("ninguno", "Sin Animación"),
];
const FLY_SPEEDS: &[(f64, &str)] = &[
    (0.5, "Lenta (0.5x)"),
    (0.8, "Suave (0.8x)"),
    (1.0, "Normal (1.0x)"),
    (1.5, "Rápida (1.5x)"),
    (2.2, "Muy Rápida (2.2x)"),
];
type FlyWinAction = Option<(&'static str, &'static str, &'static str, bool)>;
const FLY_WIN_ACTIONS: &[FlyWinAction] = &[
    Some((
        "show_desktop",
        "Mostrar Escritorio",
        "Mostrar Escritorio",
        false,
    )),
    Some((
        "display_settings",
        "Configuración de Pantalla",
        "Pantalla",
        false,
    )),
    Some((
        "control_panel",
        "Panel de Control",
        "Panel de Control",
        false,
    )),
    Some((
        "settings",
        "Configuración de Windows",
        "Configuración",
        false,
    )),
    Some((
        "apps_features",
        "Desinstalar Aplicaciones",
        "Desinstalar Apps",
        false,
    )),
    Some(("sound_settings", "Sonido y Volumen", "Sonido", false)),
    Some(("network_settings", "Red e Internet", "Red", false)),
    Some((
        "bluetooth_settings",
        "Bluetooth y Dispositivos",
        "Bluetooth",
        false,
    )),
    Some(("taskmgr", "Administrador de Tareas", "Admin. Tareas", false)),
    Some(("recycle_bin", "Papelera de Reciclaje", "Papelera", false)),
    Some(("snipping_tool", "Recortes", "Recortes", false)),
    None,
    Some(("lock_pc", "Bloquear Equipo", "Bloquear Equipo", false)),
    Some(("logoff_pc", "Cerrar Sesión", "Cerrar Sesión", false)),
    Some(("restart_pc", "Reiniciar Equipo", "Reiniciar", false)),
    Some(("shutdown_pc", "Apagar Equipo", "Apagar", true)),
];

pub enum FlyoutEvent {
    None,
    LaunchChild {
        group_id: String,
        child: Box<GroupChildEntry>,
        as_admin: bool,
    },
    ReloadConfig,
    CloseRequested,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FooterAction {
    Unpack,
    PrevPage,
    NextPage,
}

#[derive(Debug, Clone, Copy)]
pub struct GridMetrics {
    pub cols: usize,
    pub rows: usize,
    pub visible_rows: usize,
    pub cell_w: i32,
    pub cell_h: i32,
    pub card_w: i32,
    pub card_h: i32,
    pub win_w: i32,
    pub win_h: i32,
}

#[allow(clippy::too_many_arguments)]
pub fn calculate_grid_metrics(
    n_items: usize,
    icon_sz: i32,
    show_labels: bool,
    label_font_size: f32,
    label_lines: i32,
    label_gap: i32,
    label_width: i32,
    work_w: i32,
    work_h: i32,
) -> GridMetrics {
    let mut cols = if n_items <= 4 {
        n_items.max(1)
    } else if n_items <= 8 {
        4
    } else if n_items <= 15 {
        5
    } else {
        6
    };

    let line_step = ((f64::from(label_font_size) * 1.28) as i32).max(13);
    let (mut cell_w, cell_h) = if show_labels {
        let cw = if label_width > 0 {
            label_width.max(icon_sz + 24)
        } else {
            108.max(icon_sz + 48)
                .max(76 + (label_font_size as i32) * 3)
                .max((f64::from(label_font_size) * 5.6) as i32)
        };
        let ch = 106.max(
            11 + icon_sz
                + label_gap
                + ((f64::from(line_step) * (f64::from(label_lines) - 0.2)) as i32)
                + 12,
        );
        (cw, ch)
    } else {
        (72.max(icon_sz + 36), 64.max(icon_sz + 24))
    };

    let available_w = (work_w - SHADOW_M * 2 - 8).max(120);
    let grid_max_w = (available_w - PAD_X * 2).max(64);
    cell_w = cell_w.min(grid_max_w);
    cols = cols
        .min((grid_max_w / cell_w.max(1)).max(1) as usize)
        .max(1);
    let rows = n_items.max(1).div_ceil(cols).max(1);

    let chrome_h = PAD_TOP + FOOTER_H + PAD_BOTTOM;
    let grid_max_h = (work_h - SHADOW_M * 2 - chrome_h - 8).max(cell_h);
    let visible_rows = rows
        .min((grid_max_h / cell_h.max(1)).max(1) as usize)
        .max(1);

    let card_w = available_w.min(210.max((cols as i32) * cell_w + PAD_X * 2));
    let card_h = chrome_h + (visible_rows as i32) * cell_h;
    let win_w = card_w + SHADOW_M * 2;
    let win_h = card_h + SHADOW_M * 2;

    GridMetrics {
        cols,
        rows,
        visible_rows,
        cell_w,
        cell_h,
        card_w,
        card_h,
        win_w,
        win_h,
    }
}

struct FlyoutStyle {
    icon_sz: i32,
    icon_sz_hover: i32,
    show_labels: bool,
    label_font_family: String,
    label_font_size: f32,
    label_bold: bool,
    label_italic: bool,
    label_fg: (u8, u8, u8),
    label_lines: i32,
    label_align: String,
    label_gap: i32,
    label_width: i32,
    bg_opacity: f32,
    liquid_glass: bool,
    anim_style: String,
    anim_speed: f64,
    show_tooltips: bool,
    tooltip_bg: (u8, u8, u8),
    tooltip_fg: (u8, u8, u8),
    tooltip_border: (u8, u8, u8),
    tooltip_opacity: f32,
    tooltip_radius: f32,
}

impl FlyoutStyle {
    fn from_config(cfg: &Config) -> Self {
        let icon_sz = cfg
            .get_f64("appearance", "folder_icon_size", 56.0)
            .clamp(32.0, 96.0)
            .round() as i32;
        let icon_sz_hover =
            (icon_sz + ((f64::from(icon_sz) * 0.11).round() as i32).max(4)).min(108);
        let show_labels = cfg.get_bool("appearance", "folder_show_labels", true);
        let label_font_family = cfg
            .get_str("appearance", "folder_label_font_family", "Segoe UI")
            .to_string();
        let label_font_size = cfg
            .get_f64("appearance", "folder_label_font_size", 11.0)
            .clamp(8.0, 28.0) as f32;
        let label_bold = cfg.get_bool("appearance", "folder_label_bold", false);
        let label_italic = cfg.get_bool("appearance", "folder_label_italic", false);
        let label_fg = parse_hex_rgb(cfg.get_str("appearance", "folder_label_fg", "#dae2ee"));
        let label_lines = cfg
            .get_i64("appearance", "folder_label_lines", 2)
            .clamp(1, 4) as i32;
        let label_align = cfg
            .get_str("appearance", "folder_label_align", "center")
            .to_ascii_lowercase();
        let raw_gap = cfg
            .get_i64("appearance", "folder_label_gap", 0)
            .clamp(0, 30) as i32;
        let label_gap = if raw_gap > 0 {
            raw_gap
        } else {
            ((f64::from(label_font_size) * 0.75) as i32).max(9)
        };
        let label_width = cfg
            .get_i64("appearance", "folder_label_width", 0)
            .clamp(0, 260) as i32;
        let bg_opacity = cfg
            .get_f64("appearance", "folder_bg_opacity", 0.92)
            .clamp(0.0, 1.0) as f32;
        let liquid_glass = cfg
            .get_str("appearance", "folder_panel_style", "default")
            .trim()
            .eq_ignore_ascii_case("liquid_glass");
        let anim_style = cfg
            .get_str("appearance", "folder_open_animation", "despliegue")
            .trim()
            .to_ascii_lowercase();
        let anim_speed = cfg
            .get_f64("appearance", "folder_open_anim_speed", 1.0)
            .clamp(0.3, 2.5);
        let show_tooltips = cfg.get_bool("appearance", "folder_show_tooltips", true);
        let tooltip_bg = parse_hex_rgb(cfg.get_str("appearance", "folder_tooltip_bg", "#080a10"));
        let tooltip_fg = parse_hex_rgb(cfg.get_str("appearance", "folder_tooltip_fg", "#ffffff"));
        let tooltip_border =
            parse_hex_rgb(cfg.get_str("appearance", "folder_tooltip_border", "#60a5fa"));
        let tooltip_opacity = cfg
            .get_f64("appearance", "folder_tooltip_opacity", 0.99)
            .clamp(0.0, 1.0) as f32;
        let tooltip_radius = cfg
            .get_f64("appearance", "folder_tooltip_radius", 9.0)
            .clamp(4.0, 24.0) as f32;

        Self {
            icon_sz,
            icon_sz_hover,
            show_labels,
            label_font_family,
            label_font_size,
            label_bold,
            label_italic,
            label_fg,
            label_lines,
            label_align,
            label_gap,
            label_width,
            bg_opacity,
            liquid_glass,
            anim_style,
            anim_speed,
            show_tooltips,
            tooltip_bg,
            tooltip_fg,
            tooltip_border,
            tooltip_opacity,
            tooltip_radius,
        }
    }
}

struct FlyoutResources {
    dyn_brush: ID2D1SolidColorBrush,
    card_grad_brush: ID2D1LinearGradientBrush,
    round_stroke: ID2D1StrokeStyle,
    caret_geom: ID2D1PathGeometry,
    btn_fmt: IDWriteTextFormat,
    empty_title_fmt: IDWriteTextFormat,
    empty_sub_fmt: IDWriteTextFormat,
    child_layouts: Vec<(IDWriteTextLayout, bool)>,
    tip_layouts: Vec<Option<(IDWriteTextLayout, f32, f32)>>,
}

struct FlyoutInputState {
    mouse_inside: bool,
    tracking_leave: bool,
    cursor_x: f32,
    cursor_y: f32,
    press_pos: Option<(f32, f32, Instant)>,
    pending_release: Option<(f32, f32, f64)>,
    pending_rclick: Option<(f32, f32)>,
    wheel_delta: i32,
    dirty: bool,
}

pub struct GroupFlyout {
    pub hwnd: HWND,
    pub group_id: String,
    children: Vec<GroupChildEntry>,
    surface: WindowSurface,
    res: FlyoutResources,
    style: FlyoutStyle,
    grid: GridMetrics,
    pub win_x: i32,
    pub win_y: i32,
    caret_side: String,
    caret_pos: i32,
    first_row: usize,
    hovered_idx: Option<usize>,
    hovered_footer: Option<FooterAction>,
    input: Box<FlyoutInputState>,
    opened_at: Instant,
    anim_dur: f64,
    anim_done: bool,
    last_anim_pos: (i32, i32),
    esc_was_released: bool,
    mouse_was_released: bool,
    leave_started_at: Option<Instant>,
    pub menu_open: bool,
}

impl GroupFlyout {
    pub fn open(
        gfx: &GfxContext,
        cfg: &Config,
        group_id: &str,
        children: Vec<GroupChildEntry>,
        item_screen_rect: RECT,
        dock_pos: &str,
    ) -> Result<Self, String> {
        let style = FlyoutStyle::from_config(cfg);
        let icx = (item_screen_rect.left + item_screen_rect.right) / 2;
        let icy = (item_screen_rect.top + item_screen_rect.bottom) / 2;
        let work = work_area_for_point(POINT { x: icx, y: icy });
        let work_w = (work.right - work.left).max(400);
        let work_h = (work.bottom - work.top).max(300);

        let grid = calculate_grid_metrics(
            children.len(),
            style.icon_sz,
            style.show_labels,
            style.label_font_size,
            style.label_lines,
            style.label_gap,
            style.label_width,
            work_w,
            work_h,
        );

        let pos = match dock_pos {
            "top" | "bottom" | "left" | "right" => dock_pos,
            _ => "bottom",
        };
        let gap = 6;
        let (raw_x, raw_y) = match pos {
            "top" => (
                icx - grid.win_w / 2,
                item_screen_rect.bottom + gap + CARET - SHADOW_M,
            ),
            "left" => (
                item_screen_rect.right + gap + CARET - SHADOW_M,
                icy - grid.win_h / 2,
            ),
            "right" => (
                item_screen_rect.left - gap - CARET - SHADOW_M - grid.card_w,
                icy - grid.win_h / 2,
            ),
            _ => (
                icx - grid.win_w / 2,
                item_screen_rect.top - gap - CARET - SHADOW_M - grid.card_h,
            ),
        };

        let win_x = raw_x.clamp(
            work.left + 4,
            (work.right - grid.win_w - 4).max(work.left + 4),
        );
        let win_y = raw_y.clamp(
            work.top + 4,
            (work.bottom - grid.win_h - 4).max(work.top + 4),
        );
        let lo = SHADOW_M + (CARD_R as i32) + CARET;
        let caret_pos = if pos == "top" || pos == "bottom" {
            (icx - win_x).clamp(lo, (grid.win_w - lo).max(lo))
        } else {
            (icy - win_y).clamp(lo, (grid.win_h - lo).max(lo))
        };

        let mut input = Box::new(FlyoutInputState {
            mouse_inside: false,
            tracking_leave: false,
            cursor_x: -1.0,
            cursor_y: -1.0,
            press_pos: None,
            pending_release: None,
            pending_rclick: None,
            wheel_delta: 0,
            dirty: true,
        });

        let base_dur = match style.anim_style.as_str() {
            "ninguno" => 0.0,
            "rebote_suave" => 0.34,
            "zoom_suave" => 0.26,
            "cascada" => 0.36,
            "energia" => 0.30,
            "pulso_borde" => 0.32,
            _ => 0.28,
        };
        let anim_dur = if base_dur <= 0.0 {
            0.0
        } else {
            (base_dur / style.anim_speed).max(0.09)
        };
        let anim_done = anim_dur <= 0.0;

        let (init_x, init_y) = if !anim_done
            && matches!(
                style.anim_style.as_str(),
                "elevacion" | "rebote_suave" | "pulso_borde" | "energia"
            ) {
            shift_for_side(win_x, win_y, pos, 28.0)
        } else {
            (win_x, win_y)
        };

        let hwnd = create_flyout_window(init_x, init_y, grid.win_w, grid.win_h, &mut input)?;
        let surface = gfx.create_window_surface(hwnd, grid.win_w as u32, grid.win_h as u32)?;
        let res = build_flyout_resources(gfx, &surface, &style, &grid, pos, caret_pos, &children)?;

        let mut flyout = Self {
            hwnd,
            group_id: group_id.to_string(),
            children,
            surface,
            res,
            style,
            grid,
            win_x,
            win_y,
            caret_side: pos.to_string(),
            caret_pos,
            first_row: 0,
            hovered_idx: None,
            hovered_footer: None,
            input,
            opened_at: Instant::now(),
            anim_dur,
            anim_done,
            last_anim_pos: (init_x, init_y),
            esc_was_released: false,
            mouse_was_released: false,
            leave_started_at: None,
            menu_open: false,
        };

        flyout.render_frame()?;
        if flyout.style.liquid_glass && flyout.style.bg_opacity > 0.02 {
            crate::surface::set_native_blur_box(
                hwnd,
                true,
                Some((
                    SHADOW_M,
                    SHADOW_M,
                    flyout.grid.win_w - SHADOW_M,
                    flyout.grid.win_h - SHADOW_M,
                    20,
                )),
            );
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOSIZE
                    | SWP_NOACTIVATE
                    | SWP_SHOWWINDOW
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
            );
        }
        flyout.input.dirty = false;
        Ok(flyout)
    }

    pub fn is_animating(&self) -> bool {
        !self.anim_done
    }

    pub fn is_cursor_inside(&self, pt: POINT) -> bool {
        let pad = 6;
        pt.x >= self.win_x + SHADOW_M - pad
            && pt.x <= self.win_x + self.grid.win_w - SHADOW_M + pad
            && pt.y >= self.win_y + SHADOW_M - pad
            && pt.y <= self.win_y + self.grid.win_h - SHADOW_M + pad
    }

    /// Verifica Escape, clic fuera y salida por hover (sin hooks globales).
    pub fn should_dismiss(
        &mut self,
        cursor_over_dock: bool,
        hovered_dock_group_id: Option<&str>,
    ) -> bool {
        if self.menu_open {
            self.esc_was_released = false;
            self.mouse_was_released = false;
            self.leave_started_at = None;
            return false;
        }

        let elapsed = self.opened_at.elapsed().as_secs_f64();
        let esc_down = (unsafe { GetAsyncKeyState(0x1B) } & -0x8000i16) != 0;
        if !esc_down {
            self.esc_was_released = true;
        } else if self.esc_was_released && elapsed > 0.14 {
            return true;
        }

        let l_down = (unsafe { GetAsyncKeyState(0x01) } & -0x8000i16) != 0;
        let r_down = (unsafe { GetAsyncKeyState(0x02) } & -0x8000i16) != 0;
        if !l_down && !r_down {
            self.mouse_was_released = true;
        }

        let mut pt = POINT::default();
        let got_pt = unsafe { GetCursorPos(&mut pt) }.is_ok();
        let over_card = got_pt && self.is_cursor_inside(pt);
        let over_owner = cursor_over_dock && hovered_dock_group_id == Some(self.group_id.as_str());
        let over_other_dock_icon =
            cursor_over_dock && hovered_dock_group_id.is_some() && !over_owner;

        if self.mouse_was_released
            && elapsed > 0.18
            && (l_down || r_down)
            && !over_card
            && !over_owner
        {
            return true;
        }

        if over_card || over_owner || self.input.mouse_inside {
            self.leave_started_at = None;
            return false;
        }

        if elapsed < 0.24 {
            return false;
        }

        let start = *self.leave_started_at.get_or_insert_with(Instant::now);
        let delay = if over_other_dock_icon { 0.06 } else { 0.16 };
        start.elapsed().as_secs_f64() >= delay
    }

    pub fn poll_and_render(
        &mut self,
        gfx: &GfxContext,
        config_path: &Path,
        notify_hwnd: usize,
        log: &mut dyn FnMut(&str),
    ) -> Result<FlyoutEvent, String> {
        if self.input.wheel_delta != 0 {
            let delta = self.input.wheel_delta;
            self.input.wheel_delta = 0;
            let steps = (delta.abs() / 120).max(1) as isize;
            let dir = if delta > 0 { -steps } else { steps };
            let max_first = self.grid.rows.saturating_sub(self.grid.visible_rows) as isize;
            let next_row = ((self.first_row as isize) + dir).clamp(0, max_first) as usize;
            if next_row != self.first_row {
                self.first_row = next_row;
                self.update_hover();
                self.input.dirty = true;
            }
        }

        if self.input.mouse_inside {
            let prev_h = self.hovered_idx;
            let prev_f = self.hovered_footer;
            self.update_hover();
            if self.hovered_idx != prev_h || self.hovered_footer != prev_f {
                self.input.dirty = true;
            }
        } else if self.hovered_idx.is_some() || self.hovered_footer.is_some() {
            self.hovered_idx = None;
            self.hovered_footer = None;
            self.input.dirty = true;
        }

        if let Some((rx, ry, held)) = self.input.pending_release.take() {
            if held < LONG_PRESS_SECS {
                if let Some(act) = self.hit_test_footer(rx, ry) {
                    match act {
                        FooterAction::Unpack => {
                            if let Err(e) = ungroup_in_config(config_path, &self.group_id) {
                                log(&format!("[Flyout] Error desagrupando carpeta: {e}"));
                            } else {
                                return Ok(FlyoutEvent::ReloadConfig);
                            }
                        }
                        FooterAction::PrevPage => {
                            if self.first_row > 0 {
                                self.first_row -= 1;
                                self.input.dirty = true;
                            }
                        }
                        FooterAction::NextPage => {
                            if self.first_row + self.grid.visible_rows < self.grid.rows {
                                self.first_row += 1;
                                self.input.dirty = true;
                            }
                        }
                    }
                } else if let Some(idx) = self.hit_test_child(rx, ry) {
                    if let Some(ch) = self.children.get(idx).cloned() {
                        return Ok(FlyoutEvent::LaunchChild {
                            group_id: self.group_id.clone(),
                            child: Box::new(ch),
                            as_admin: false,
                        });
                    }
                }
            }
        }

        if let Some((rx, ry)) = self.input.pending_rclick.take() {
            let ev = self.show_context_menu(gfx, rx, ry, config_path, notify_hwnd, log);
            if !matches!(ev, FlyoutEvent::None) {
                return Ok(ev);
            }
        }

        if !self.anim_done || self.input.dirty {
            self.input.dirty = false;
            self.render_frame()?;
        }

        Ok(FlyoutEvent::None)
    }

    fn update_hover(&mut self) {
        let x = self.input.cursor_x;
        let y = self.input.cursor_y;
        self.hovered_idx = self.hit_test_child(x, y);
        self.hovered_footer = self.hit_test_footer(x, y);
    }

    fn hit_test_child(&self, x: f32, y: f32) -> Option<usize> {
        let grid_top = (SHADOW_M + PAD_TOP) as f32;
        let grid_w = (self.grid.cols as i32) * self.grid.cell_w;
        let gx0 = (SHADOW_M + (self.grid.card_w - grid_w) / 2) as f32;
        let first = self.first_row * self.grid.cols;
        let stop = self
            .children
            .len()
            .min(first + self.grid.visible_rows * self.grid.cols);

        for idx in first..stop {
            let rel = idx - first;
            let row = (rel / self.grid.cols) as i32;
            let col = (rel % self.grid.cols) as i32;
            let cx1 = gx0 + (col * self.grid.cell_w) as f32;
            let cy1 = grid_top + (row * self.grid.cell_h) as f32;
            let cx2 = cx1 + self.grid.cell_w as f32;
            let cy2 = cy1 + self.grid.cell_h as f32;
            if x >= cx1 && x <= cx2 && y >= cy1 && y <= cy2 {
                return Some(idx);
            }
        }
        None
    }

    fn footer_rects(&self) -> (D2D_RECT_F, Option<D2D_RECT_F>, Option<D2D_RECT_F>) {
        let scrollable = self.grid.rows > self.grid.visible_rows;
        let footer_y = (self.grid.win_h - SHADOW_M - FOOTER_H - PAD_BOTTOM + 8) as f32;
        let bh = 28.0f32;
        let avail = self.grid.card_w - PAD_X * 2 - if scrollable { 60 } else { 0 };
        let btn_w = 136.min(avail.max(88)) as f32;
        let bx1 = SHADOW_M as f32 + (self.grid.card_w as f32 - btn_w) * 0.5;
        let bx2 = bx1 + btn_w;
        let unpack = D2D_RECT_F {
            left: bx1,
            top: footer_y,
            right: bx2,
            bottom: footer_y + bh,
        };
        let prev = if scrollable && self.first_row > 0 {
            Some(D2D_RECT_F {
                left: bx1 - 30.0,
                top: footer_y,
                right: bx1 - 4.0,
                bottom: footer_y + bh,
            })
        } else {
            None
        };
        let next = if scrollable && self.first_row + self.grid.visible_rows < self.grid.rows {
            Some(D2D_RECT_F {
                left: bx2 + 4.0,
                top: footer_y,
                right: bx2 + 30.0,
                bottom: footer_y + bh,
            })
        } else {
            None
        };
        (unpack, prev, next)
    }

    fn hit_test_footer(&self, x: f32, y: f32) -> Option<FooterAction> {
        let (unpack, prev, next) = self.footer_rects();
        let in_r = |r: D2D_RECT_F| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
        if in_r(unpack) {
            return Some(FooterAction::Unpack);
        }
        if prev.is_some_and(in_r) {
            return Some(FooterAction::PrevPage);
        }
        if next.is_some_and(in_r) {
            return Some(FooterAction::NextPage);
        }
        None
    }

    fn show_context_menu(
        &mut self,
        gfx: &GfxContext,
        cx: f32,
        cy: f32,
        config_path: &Path,
        notify_hwnd: usize,
        log: &mut dyn FnMut(&str),
    ) -> FlyoutEvent {
        let hit_idx = self.hit_test_child(cx, cy);
        let menu_theme = Config::load(config_path)
            .map(|c| MenuTheme::from_config(&c))
            .unwrap_or(MenuTheme::Black);
        let mut entries: Vec<MenuEntry> = Vec::new();

        if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
            let lbl_name = if ch.name.is_empty() {
                "Elemento"
            } else {
                ch.name.as_str()
            };
            let is_action = ch.kind == ItemKind::Action;
            let open_lbl = if is_action {
                format!("Ejecutar {lbl_name}")
            } else {
                format!("Abrir {lbl_name}")
            };
            entries.push(MenuEntry::action_icon(
                CMD_FLY_OPEN_CHILD,
                open_lbl,
                if is_action { "run" } else { "open" },
            ));
            if !is_action {
                let clean_t = ch.target.trim().trim_matches('"');
                let exists = !clean_t.is_empty() && Path::new(clean_t).exists();
                let is_url = clean_t.to_ascii_lowercase().starts_with("http://")
                    || clean_t.to_ascii_lowercase().starts_with("https://");
                if exists {
                    entries.push(MenuEntry::action_icon(
                        CMD_FLY_OPEN_LOC,
                        "Abrir ubicación del archivo",
                        "folder",
                    ));
                }
                if exists || is_url {
                    let mut sh = vec![
                        MenuEntry::action_icon(
                            CMD_FLY_SHARE_COPY,
                            if is_url {
                                "Copiar enlace"
                            } else {
                                "Copiar ruta del archivo"
                            },
                            "copy",
                        ),
                        MenuEntry::action_icon(
                            CMD_FLY_SHARE_MAIL,
                            if is_url {
                                "Enviar enlace por correo..."
                            } else {
                                "Enviar por correo electrónico..."
                            },
                            "share",
                        ),
                    ];
                    if exists {
                        sh.push(MenuEntry::separator());
                        sh.push(MenuEntry::action_icon(
                            CMD_FLY_SHARE_PROPS,
                            "Propiedades de Windows...",
                            "info",
                        ));
                    }
                    entries.push(MenuEntry::submenu_icon("Compartir", "share", sh));
                }
            }
            let mut edit_sub = vec![
                MenuEntry::yellow(CMD_FLY_PICK_CHILD_ICON, "Cambiar icono...").with_icon("picture"),
                MenuEntry::action(CMD_FLY_PICK_CHILD_FILE, "Elegir imagen desde archivo..."),
            ];
            if !is_action || !ch.icon_path.is_empty() {
                edit_sub.push(
                    MenuEntry::red(CMD_FLY_RESTORE_CHILD, "Restaurar icono original")
                        .with_icon("undo"),
                );
            }
            edit_sub.push(MenuEntry::action_icon(
                CMD_FLY_RENAME_CHILD,
                "Cambiar nombre...",
                "rename",
            ));
            if !is_action {
                edit_sub.push(MenuEntry::separator());
                edit_sub.push(MenuEntry::action(
                    CMD_FLY_ADMIN_CHILD,
                    "Ejecutar como administrador",
                ));
            }
            edit_sub.push(MenuEntry::separator());
            edit_sub.push(MenuEntry::action_icon(
                CMD_FLY_EXTRACT_CHILD,
                "Sacar a la Dockbar",
                "unpin",
            ));
            edit_sub.push(MenuEntry::danger_icon(
                CMD_FLY_REMOVE_CHILD,
                "Quitar de esta carpeta",
                "delete",
            ));
            entries.push(MenuEntry::submenu_icon("Editar elemento", "more", edit_sub));
            entries.push(MenuEntry::separator());
        }

        let folder_sub = vec![
            MenuEntry::action_icon(CMD_FLY_ADD_FILE, "Añadir archivo a esta carpeta...", "add"),
            MenuEntry::yellow(CMD_FLY_PICK_GROUP_ICON, "Cambiar icono de la carpeta...")
                .with_icon("picture"),
            MenuEntry::action(CMD_FLY_PICK_GROUP_FILE, "Elegir imagen desde archivo..."),
            MenuEntry::red(
                CMD_FLY_RESTORE_GROUP,
                "Restaurar icono original de la carpeta",
            )
            .with_icon("undo"),
            MenuEntry::action_icon(
                CMD_FLY_RENAME_GROUP,
                "Cambiar nombre de la carpeta...",
                "rename",
            ),
            MenuEntry::action(CMD_FLY_UNGROUP, "Desagrupar todos los elementos"),
        ];
        entries.push(MenuEntry::submenu_icon(
            "Opciones de carpeta",
            "folder",
            folder_sub,
        ));
        entries.push(MenuEntry::submenu_icon(
            "Transparencia de carpeta",
            "style",
            FLY_OPACITIES
                .iter()
                .enumerate()
                .map(|(k, (lbl, val))| {
                    MenuEntry::checked(
                        CMD_FLY_OP_BASE + k,
                        *lbl,
                        (f64::from(self.style.bg_opacity) - *val).abs() < 0.08,
                    )
                })
                .collect(),
        ));
        entries.push(MenuEntry::submenu_icon(
            "Animación al desplegar",
            "style",
            FLY_ANIMS
                .iter()
                .enumerate()
                .map(|(k, (key, lbl))| {
                    MenuEntry::checked(CMD_FLY_ANIM_BASE + k, *lbl, self.style.anim_style == *key)
                })
                .collect(),
        ));
        entries.push(MenuEntry::submenu_icon(
            "Rapidez de animación",
            "size",
            FLY_SPEEDS
                .iter()
                .enumerate()
                .map(|(k, (val, lbl))| {
                    MenuEntry::checked(
                        CMD_FLY_SPD_BASE + k,
                        *lbl,
                        (self.style.anim_speed - *val).abs() < 0.15,
                    )
                })
                .collect(),
        ));
        entries.push(MenuEntry::submenu_icon(
            "Añadir acción de Windows",
            "windows",
            FLY_WIN_ACTIONS
                .iter()
                .enumerate()
                .map(|(k, entry)| match entry {
                    Some((_, lbl, _, danger)) => {
                        if *danger {
                            MenuEntry::danger(CMD_FLY_WINACT_BASE + k, *lbl)
                        } else {
                            MenuEntry::action(CMD_FLY_WINACT_BASE + k, *lbl)
                        }
                    }
                    None => MenuEntry::separator(),
                })
                .collect(),
        ));
        entries.push(MenuEntry::separator());
        entries.push(MenuEntry::action_icon(CMD_FLY_CLOSE, "Cerrar", "close"));

        let mut pt = POINT {
            x: cx.round() as i32,
            y: cy.round() as i32,
        };
        self.menu_open = true;
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
        }
        let cmd = show_dock_menu(gfx, self.hwnd, pt, &entries, menu_theme).unwrap_or(0);
        self.menu_open = false;
        self.mouse_was_released = false;
        self.esc_was_released = false;
        self.leave_started_at = None;

        match cmd {
            CMD_FLY_OPEN_CHILD => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)).cloned() {
                    return FlyoutEvent::LaunchChild {
                        group_id: self.group_id.clone(),
                        child: Box::new(ch),
                        as_admin: false,
                    };
                }
            }
            CMD_FLY_ADMIN_CHILD => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)).cloned() {
                    return FlyoutEvent::LaunchChild {
                        group_id: self.group_id.clone(),
                        child: Box::new(ch),
                        as_admin: true,
                    };
                }
            }
            CMD_FLY_OPEN_LOC => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    open_file_location(&ch.target, log);
                }
            }
            CMD_FLY_SHARE_COPY => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    crate::app_catalog::copy_text_to_clipboard(ch.target.trim().trim_matches('"'));
                }
            }
            CMD_FLY_SHARE_MAIL => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    let uri = format!(
                        "mailto:?subject={}&body={}",
                        ch.name.replace(' ', "%20"),
                        ch.target.trim().trim_matches('"').replace(' ', "%20")
                    );
                    let _ = shell_exec("open", &uri, "", "Correo", log);
                }
            }
            CMD_FLY_SHARE_PROPS => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    let _ = shell_exec(
                        "properties",
                        ch.target.trim().trim_matches('"'),
                        "",
                        "Propiedades",
                        log,
                    );
                }
            }
            CMD_FLY_RENAME_CHILD => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)).cloned() {
                    if let Some(new_name) = prompt_text_modal(
                        gfx,
                        self.hwnd,
                        "Cambiar Nombre",
                        "Nuevo nombre del elemento:",
                        &ch.name,
                        menu_theme,
                    ) {
                        if rename_in_config(config_path, &self.group_id, Some(&ch.id), &new_name)
                            .is_ok()
                        {
                            return FlyoutEvent::ReloadConfig;
                        }
                    }
                }
            }
            CMD_FLY_RENAME_GROUP => {
                if let Some(new_name) = prompt_text_modal(
                    gfx,
                    self.hwnd,
                    "Renombrar Carpeta",
                    "Nuevo nombre de la carpeta:",
                    "",
                    menu_theme,
                ) {
                    if rename_in_config(config_path, &self.group_id, None, &new_name).is_ok() {
                        return FlyoutEvent::ReloadConfig;
                    }
                }
            }
            CMD_FLY_ADD_FILE => {
                if let Some(path) = settings_server::open_file_dialog(
                    "Añadir archivo a la carpeta",
                    "Programas y archivos (*.exe;*.lnk;*.bat;*.cmd)\0*.exe;*.lnk;*.bat;*.cmd\0Todos los archivos (*.*)\0*.*\0\0",
                ) {
                    let name = Path::new(&path)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Aplicación")
                        .to_string();
                    let cache_dir = alioth_core::paths::app_dir().join("cache").join("icons");
                    let icon =
                        crate::icon_extract::extract_icon_to_png(&path, "", &cache_dir, 128)
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();
                    let new_child = serde_json::json!({
                        "id": format!("ch_{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) & 0xFFFF_FFFF_FFFF),
                        "type": "app",
                        "name": name,
                        "target": path,
                        "args": "",
                        "icon_path": icon,
                        "run_as_admin": false
                    });
                    if add_child_in_config(config_path, &self.group_id, new_child).is_ok() {
                        return FlyoutEvent::ReloadConfig;
                    }
                }
            }
            c if (CMD_FLY_OP_BASE..CMD_FLY_OP_BASE + FLY_OPACITIES.len()).contains(&c) => {
                let v = FLY_OPACITIES[c - CMD_FLY_OP_BASE].1;
                if set_appearance_opt(config_path, "folder_bg_opacity", serde_json::json!(v))
                    .is_ok()
                {
                    return FlyoutEvent::ReloadConfig;
                }
            }
            c if (CMD_FLY_ANIM_BASE..CMD_FLY_ANIM_BASE + FLY_ANIMS.len()).contains(&c) => {
                let k = FLY_ANIMS[c - CMD_FLY_ANIM_BASE].0;
                if set_appearance_opt(config_path, "folder_open_animation", serde_json::json!(k))
                    .is_ok()
                {
                    return FlyoutEvent::ReloadConfig;
                }
            }
            c if (CMD_FLY_SPD_BASE..CMD_FLY_SPD_BASE + FLY_SPEEDS.len()).contains(&c) => {
                let v = FLY_SPEEDS[c - CMD_FLY_SPD_BASE].0;
                if set_appearance_opt(config_path, "folder_open_anim_speed", serde_json::json!(v))
                    .is_ok()
                {
                    return FlyoutEvent::ReloadConfig;
                }
            }
            c if (CMD_FLY_WINACT_BASE..CMD_FLY_WINACT_BASE + FLY_WIN_ACTIONS.len()).contains(&c) => {
                if let Some((t, _, n, _)) = FLY_WIN_ACTIONS[c - CMD_FLY_WINACT_BASE] {
                    let act = serde_json::json!({
                        "id": format!("act_{:x}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) & 0xFFFF_FFFF_FFFF),
                        "type": "action",
                        "name": n,
                        "action_type": t
                    });
                    if add_child_in_config(config_path, &self.group_id, act).is_ok() {
                        return FlyoutEvent::ReloadConfig;
                    }
                }
            }
            CMD_FLY_PICK_CHILD_ICON => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    if let Err(e) = settings_server::open_settings_ui(
                        config_path,
                        notify_hwnd,
                        Some(&self.group_id),
                        Some(&ch.id),
                        None,
                    ) {
                        log(&format!(
                            "[Flyout] Error abriendo selector de icono hijo: {e}"
                        ));
                    }
                    return FlyoutEvent::CloseRequested;
                }
            }
            CMD_FLY_EXTRACT_CHILD => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    if let Err(e) = extract_child_in_config(config_path, &self.group_id, &ch.id) {
                        log(&format!(
                            "[Flyout] Error extrayendo elemento a Dockbar: {e}"
                        ));
                    } else {
                        return FlyoutEvent::ReloadConfig;
                    }
                }
            }
            CMD_FLY_REMOVE_CHILD => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    if let Err(e) = remove_child_in_config(config_path, &self.group_id, &ch.id) {
                        log(&format!("[Flyout] Error quitando elemento de carpeta: {e}"));
                    } else {
                        return FlyoutEvent::ReloadConfig;
                    }
                }
            }
            CMD_FLY_PICK_CHILD_FILE | CMD_FLY_RESTORE_CHILD => {
                if let Some(ch) = hit_idx.and_then(|i| self.children.get(i)) {
                    let icon = if cmd == CMD_FLY_RESTORE_CHILD {
                        Some(String::new())
                    } else {
                        settings_server::pick_icon_file_import()
                    };
                    if let Some(icon) = icon {
                        match set_icon_in_config(config_path, &self.group_id, Some(&ch.id), &icon) {
                            Ok(()) => return FlyoutEvent::ReloadConfig,
                            Err(e) => log(&format!("[Flyout] Error cambiando icono: {e}")),
                        }
                    }
                }
            }
            CMD_FLY_PICK_GROUP_FILE | CMD_FLY_RESTORE_GROUP => {
                let icon = if cmd == CMD_FLY_RESTORE_GROUP {
                    Some(String::new())
                } else {
                    settings_server::pick_icon_file_import()
                };
                if let Some(icon) = icon {
                    match set_icon_in_config(config_path, &self.group_id, None, &icon) {
                        Ok(()) => return FlyoutEvent::ReloadConfig,
                        Err(e) => log(&format!("[Flyout] Error cambiando icono: {e}")),
                    }
                }
            }
            CMD_FLY_PICK_GROUP_ICON => {
                if let Err(e) = settings_server::open_settings_ui(
                    config_path,
                    notify_hwnd,
                    Some(&self.group_id),
                    None,
                    None,
                ) {
                    log(&format!(
                        "[Flyout] Error abriendo selector de icono de carpeta: {e}"
                    ));
                }
                return FlyoutEvent::CloseRequested;
            }
            CMD_FLY_UNGROUP => {
                if let Err(e) = ungroup_in_config(config_path, &self.group_id) {
                    log(&format!("[Flyout] Error desagrupando carpeta: {e}"));
                } else {
                    return FlyoutEvent::ReloadConfig;
                }
            }
            CMD_FLY_CLOSE => {
                return FlyoutEvent::CloseRequested;
            }
            _ => {}
        }

        FlyoutEvent::None
    }

    fn render_frame(&mut self) -> Result<(), String> {
        let t = if self.anim_dur <= 0.0 || self.anim_done {
            1.0
        } else {
            let p = (self.opened_at.elapsed().as_secs_f64() / self.anim_dur).min(1.0);
            if p >= 1.0 {
                self.anim_done = true;
            }
            p
        };

        let st = self.style.anim_style.as_str();
        let mut alpha_mult = 1.0f32;
        let mut cascade_t: Option<f64> = None;
        let mut pulse_glow = 0.0f32;
        let mut sheen_t: Option<f64> = None;
        let mut clip_rect: Option<D2D_RECT_F> = None;
        let mut xf = Matrix3x2::identity();

        let w = self.grid.win_w as f32;
        let h = self.grid.win_h as f32;
        let m = SHADOW_M as f32;
        let anchor = match self.caret_side.as_str() {
            "top" => Vector2 {
                x: self.caret_pos as f32,
                y: m,
            },
            "left" => Vector2 {
                x: m,
                y: self.caret_pos as f32,
            },
            "right" => Vector2 {
                x: w - m,
                y: self.caret_pos as f32,
            },
            _ => Vector2 {
                x: self.caret_pos as f32,
                y: h - m,
            },
        };

        if t < 1.0 {
            match st {
                "elevacion" => {
                    let eased = 1.0 - (1.0 - t).powi(4);
                    let shift = (1.0 - eased) * 28.0;
                    alpha_mult = (0.14 + 0.86 * (t / 0.52).min(1.0)) as f32;
                    let (px, py) = shift_for_side(self.win_x, self.win_y, &self.caret_side, shift);
                    self.move_window_if_needed(px, py);
                }
                "rebote_suave" => {
                    let s = 1.0 + 2.2 * (t - 1.0).powi(3) + 1.2 * (t - 1.0).powi(2);
                    let shift = (1.0 - s) * 30.0;
                    alpha_mult = (0.16 + 0.84 * (t / 0.38).min(1.0)) as f32;
                    let (px, py) = shift_for_side(self.win_x, self.win_y, &self.caret_side, shift);
                    self.move_window_if_needed(px, py);
                }
                "despliegue" | "zoom_suave" => {
                    let eased = (1.0 - (1.0 - t).powi(3)) as f32;
                    let min_sc = if st == "despliegue" { 0.86 } else { 0.64 };
                    let sc = (min_sc + (1.0 - min_sc) * eased).min(1.0);
                    let shift = (1.0 - eased) * if st == "despliegue" { 22.0 } else { 14.0 };
                    let (dx, dy) = match self.caret_side.as_str() {
                        "top" => (0.0, -shift),
                        "left" => (-shift, 0.0),
                        "right" => (shift, 0.0),
                        _ => (0.0, shift),
                    };
                    alpha_mult = (0.16 + 0.84 * (t / 0.45).min(1.0)) as f32;
                    let scale_m = Matrix3x2::scale_around(sc, sc, anchor);
                    xf = Matrix3x2 {
                        m31: scale_m.m31 + dx,
                        m32: scale_m.m32 + dy,
                        ..scale_m
                    };
                }
                "cascada" => {
                    cascade_t = Some(t);
                    if t < 0.42 {
                        alpha_mult = (t / 0.42).clamp(0.08, 1.0) as f32;
                    }
                }
                "cortina" => {
                    let eased = (1.0 - (1.0 - t).powi(3)) as f32;
                    let frac = 0.16 + 0.84 * eased;
                    alpha_mult = (0.20 + 0.80 * (t / 0.42).min(1.0)) as f32;
                    clip_rect = Some(match self.caret_side.as_str() {
                        "top" => D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: w,
                            bottom: (h * frac).max(12.0),
                        },
                        "left" => D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: (w * frac).max(12.0),
                            bottom: h,
                        },
                        "right" => D2D_RECT_F {
                            left: w - (w * frac).max(12.0),
                            top: 0.0,
                            right: w,
                            bottom: h,
                        },
                        _ => D2D_RECT_F {
                            left: 0.0,
                            top: h - (h * frac).max(12.0),
                            right: w,
                            bottom: h,
                        },
                    });
                }
                "pulso_borde" => {
                    let eased = 1.0 - (1.0 - t).powi(3);
                    let shift = (1.0 - eased) * 24.0;
                    alpha_mult = (0.18 + 0.82 * (t / 0.42).min(1.0)) as f32;
                    pulse_glow = (std::f64::consts::PI * t).sin() as f32;
                    let (px, py) = shift_for_side(self.win_x, self.win_y, &self.caret_side, shift);
                    self.move_window_if_needed(px, py);
                }
                "energia" => {
                    let eased = 1.0 - (1.0 - t).powi(3);
                    let shift = (1.0 - eased) * 24.0;
                    alpha_mult = (0.18 + 0.82 * (t / 0.44).min(1.0)) as f32;
                    sheen_t = Some(eased);
                    let (px, py) = shift_for_side(self.win_x, self.win_y, &self.caret_side, shift);
                    self.move_window_if_needed(px, py);
                }
                _ => {}
            }
        } else {
            self.move_window_if_needed(self.win_x, self.win_y);
        }

        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let brush = &self.res.dyn_brush;

        unsafe {
            ctx.SetTransform(&xf);
            if let Some(cr) = clip_rect.as_ref() {
                ctx.PushAxisAlignedClip(cr, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }
            self.res.card_grad_brush.SetOpacity(alpha_mult);
        }

        let card_rect = D2D_RECT_F {
            left: m,
            top: m,
            right: w - m,
            bottom: h - m,
        };

        // Sombra suave exterior multicapa
        if self.style.bg_opacity > 0.02 {
            let sh_base = self.style.bg_opacity * alpha_mult * 0.22;
            for (exp, y_off, mult) in [
                (10.0f32, 4.0f32, 0.28f32),
                (6.0, 3.0, 0.48),
                (2.5, 1.5, 0.72),
            ] {
                let a = ((sh_base * mult * 255.0).round() as i32).clamp(0, 110) as u8;
                if a > 2 {
                    set_rgba(brush, 0, 0, 0, a);
                    let s_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: card_rect.left - exp,
                            top: card_rect.top - exp + y_off,
                            right: card_rect.right + exp,
                            bottom: card_rect.bottom + exp + y_off,
                        },
                        radiusX: CARD_R + exp,
                        radiusY: CARD_R + exp,
                    };
                    unsafe {
                        ctx.FillRoundedRectangle(&s_rr, brush);
                    }
                }
            }
        }

        // Tarjeta de cristal degradado + triángulo puntero
        let card_rr = D2D1_ROUNDED_RECT {
            rect: card_rect,
            radiusX: CARD_R,
            radiusY: CARD_R,
        };
        unsafe {
            ctx.FillGeometry(&self.res.caret_geom, &self.res.card_grad_brush, None);
            ctx.FillRoundedRectangle(&card_rr, &self.res.card_grad_brush);
        }

        // Borde cristalino sutil (y pulso luminoso en "pulso_borde", más reflejo especular en "liquid_glass")
        if self.style.liquid_glass {
            let rim_a =
                ((110.0 * (0.25 + 0.75 * self.style.bg_opacity) * alpha_mult) as u8).max(16);
            set_rgba(brush, 255, 255, 255, rim_a);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: card_rect.left + CARD_R,
                        y: card_rect.top + 1.5,
                    },
                    Vector2 {
                        x: card_rect.right - CARD_R,
                        y: card_rect.top + 1.5,
                    },
                    brush,
                    1.6,
                    None,
                );
            }
        }
        let border_a = if self.style.liquid_glass {
            ((86.0 * (0.3 + 0.7 * self.style.bg_opacity) * alpha_mult) as u8).max(14)
        } else {
            ((48.0 * (0.3 + 0.7 * self.style.bg_opacity) * alpha_mult) as u8).max(8)
        };
        set_rgba(brush, 255, 255, 255, border_a);
        unsafe {
            ctx.DrawRoundedRectangle(&card_rr, brush, 1.0, None);
        }
        if pulse_glow > 0.04 {
            set_rgba(brush, 96, 165, 250, (210.0 * pulse_glow * alpha_mult) as u8);
            unsafe {
                ctx.DrawRoundedRectangle(&card_rr, brush, 2.8, None);
            }
        }

        // Divisor sutil del pie
        let footer_y = (self.grid.win_h - SHADOW_M - FOOTER_H - PAD_BOTTOM + 8) as f32;
        let div_a = ((28.0 * (0.25 + 0.75 * self.style.bg_opacity) * alpha_mult) as u8).max(8);
        set_rgba(brush, 255, 255, 255, div_a);
        unsafe {
            ctx.DrawLine(
                Vector2 {
                    x: card_rect.left + PAD_X as f32,
                    y: footer_y - 7.0,
                },
                Vector2 {
                    x: card_rect.right - PAD_X as f32,
                    y: footer_y - 7.0,
                },
                brush,
                1.0,
                None,
            );
        }

        let grid_top = (SHADOW_M + PAD_TOP) as f32;
        if self.children.is_empty() {
            let title_r = D2D_RECT_F {
                left: card_rect.left + 12.0,
                top: grid_top + (self.grid.cell_h as f32) * 0.28,
                right: card_rect.right - 12.0,
                bottom: grid_top + (self.grid.cell_h as f32) * 0.56,
            };
            let sub_r = D2D_RECT_F {
                left: card_rect.left + 12.0,
                top: grid_top + (self.grid.cell_h as f32) * 0.52,
                right: card_rect.right - 12.0,
                bottom: grid_top + (self.grid.cell_h as f32) * 0.84,
            };
            let t1: Vec<u16> = "Carpeta vacía".encode_utf16().collect();
            let t2: Vec<u16> = "Clic derecho para opciones".encode_utf16().collect();
            set_rgba(brush, 203, 213, 225, (235.0 * alpha_mult) as u8);
            unsafe {
                ctx.DrawText(
                    &t1,
                    &self.res.empty_title_fmt,
                    &title_r,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            set_rgba(brush, 148, 163, 184, (215.0 * alpha_mult) as u8);
            unsafe {
                ctx.DrawText(
                    &t2,
                    &self.res.empty_sub_fmt,
                    &sub_r,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        } else {
            let grid_w = (self.grid.cols as i32) * self.grid.cell_w;
            let gx0 = (SHADOW_M + (self.grid.card_w - grid_w) / 2) as f32;
            let first = self.first_row * self.grid.cols;
            let stop = self
                .children
                .len()
                .min(first + self.grid.visible_rows * self.grid.cols);
            let mut hovered_tip: Option<(usize, f32, f32, f32)> = None;

            for idx in first..stop {
                let rel = idx - first;
                let row = (rel / self.grid.cols) as i32;
                let col = (rel % self.grid.cols) as i32;
                let cx1 = gx0 + (col * self.grid.cell_w) as f32;
                let cy1 = grid_top + (row * self.grid.cell_h) as f32;
                let cx2 = cx1 + self.grid.cell_w as f32;
                let cy2 = cy1 + self.grid.cell_h as f32;

                let (cell_alpha, pop_sc, y_slide) = if let Some(ct) = cascade_t {
                    let stagger = (((row + col) as f64) * 0.055).min(0.54);
                    let ip = ((ct - stagger) / 0.44).clamp(0.0, 1.0);
                    if ip <= 0.01 {
                        continue;
                    }
                    let eased_ip = 1.0 - (1.0 - ip).powi(3);
                    let sc = (0.66
                        + 0.34 * (1.0 + 1.35 * (ip - 1.0).powi(3) + 1.35 * (ip - 1.0).powi(2)))
                    .clamp(0.62, 1.06) as f32;
                    let fade = (ip / 0.65).min(1.0) as f32;
                    (fade * alpha_mult, sc, ((1.0 - eased_ip) * 14.0) as f32)
                } else {
                    (alpha_mult, 1.0f32, 0.0f32)
                };

                let is_hov = self.hovered_idx == Some(idx) && cascade_t.is_none();
                if is_hov {
                    let hov_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cx1 + 4.0,
                            top: cy1 + 3.0,
                            right: cx2 - 4.0,
                            bottom: cy2 - 3.0,
                        },
                        radiusX: 14.0,
                        radiusY: 14.0,
                    };
                    set_rgba(brush, 96, 165, 250, (46.0 * cell_alpha) as u8);
                    unsafe {
                        ctx.FillRoundedRectangle(&hov_rr, brush);
                    }
                    set_rgba(brush, 147, 197, 253, (150.0 * cell_alpha) as u8);
                    unsafe {
                        ctx.DrawRoundedRectangle(&hov_rr, brush, 1.0, None);
                    }
                }

                let base_sz = if is_hov {
                    self.style.icon_sz_hover
                } else {
                    self.style.icon_sz
                } as f32;
                let child = &self.children[idx];
                let draw_sz = (base_sz * pop_sc * (child.icon_scale as f32)).max(10.0);
                let ix = cx1 + ((self.grid.cell_w as f32) - draw_sz) * 0.5;
                let base_iy = if self.style.show_labels {
                    cy1 + if is_hov { 8.0 } else { 11.0 }
                } else {
                    cy1 + ((self.grid.cell_h as f32) - base_sz) * 0.5
                        - if is_hov { 2.0 } else { 0.0 }
                };
                let iy = base_iy + (base_sz - draw_sz) * 0.5 + y_slide;
                let ic_rect = D2D_RECT_F {
                    left: ix,
                    top: iy,
                    right: ix + draw_sz,
                    bottom: iy + draw_sz,
                };

                if let Some(bmp) = child.bitmap.as_ref() {
                    // Sombra suave bajo el icono
                    let sh_r = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: ic_rect.left + draw_sz * 0.10,
                            top: ic_rect.top + draw_sz * 0.14 + 2.5,
                            right: ic_rect.right - draw_sz * 0.10,
                            bottom: ic_rect.bottom - draw_sz * 0.04 + 2.5,
                        },
                        radiusX: draw_sz * 0.22,
                        radiusY: draw_sz * 0.22,
                    };
                    set_rgba(brush, 0, 0, 0, (68.0 * cell_alpha) as u8);
                    unsafe {
                        ctx.FillRoundedRectangle(&sh_r, brush);
                        ctx.DrawBitmap(
                            bmp,
                            Some(&ic_rect),
                            cell_alpha,
                            D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                            None,
                            None,
                        );
                    }
                } else if child.kind == ItemKind::Action {
                    draw_action_vector_icon(
                        ctx,
                        brush,
                        &self.res.round_stroke,
                        ic_rect,
                        &child.action_type,
                    );
                } else {
                    let fb_rr = D2D1_ROUNDED_RECT {
                        rect: ic_rect,
                        radiusX: draw_sz * 0.24,
                        radiusY: draw_sz * 0.24,
                    };
                    set_rgba(brush, 38, 49, 72, (220.0 * cell_alpha) as u8);
                    unsafe {
                        ctx.FillRoundedRectangle(&fb_rr, brush);
                    }
                    set_rgba(brush, 255, 255, 255, (70.0 * cell_alpha) as u8);
                    unsafe {
                        ctx.DrawRoundedRectangle(&fb_rr, brush, 1.2, None);
                    }
                }

                let mut is_truncated = false;
                if let Some((layout, trunc)) = self.res.child_layouts.get(idx) {
                    is_truncated = *trunc;
                    if self.style.show_labels {
                        let ly = cy1
                            + 11.0
                            + (self.style.icon_sz as f32)
                            + (self.style.label_gap as f32)
                            + y_slide * 0.55;
                        set_rgba(
                            brush,
                            self.style.label_fg.0,
                            self.style.label_fg.1,
                            self.style.label_fg.2,
                            (255.0 * cell_alpha) as u8,
                        );
                        unsafe {
                            ctx.DrawTextLayout(
                                Vector2 {
                                    x: cx1 + 5.0,
                                    y: ly,
                                },
                                layout,
                                brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            );
                        }
                    }
                }

                if is_hov && self.style.show_tooltips && (is_truncated || !self.style.show_labels) {
                    hovered_tip = Some((idx, cx1, cx2, cy1));
                }
            }

            if let Some((tip_idx, hx1, hx2, hy1)) = hovered_tip {
                self.draw_tooltip(tip_idx, (hx1 + hx2) * 0.5, hy1, alpha_mult);
            }
        }

        // Botón inferior "Desagrupar" y controles de paginación
        let (unpack_r, prev_r, next_r) = self.footer_rects();
        let hov_unpack = self.hovered_footer == Some(FooterAction::Unpack);
        let up_rr = D2D1_ROUNDED_RECT {
            rect: unpack_r,
            radiusX: 9.0,
            radiusY: 9.0,
        };
        if hov_unpack {
            set_rgba(brush, 239, 68, 68, (155.0 * alpha_mult) as u8);
        } else {
            set_rgba(brush, 255, 255, 255, (18.0 * alpha_mult) as u8);
        }
        unsafe {
            ctx.FillRoundedRectangle(&up_rr, brush);
        }
        if hov_unpack {
            set_rgba(brush, 252, 165, 165, (225.0 * alpha_mult) as u8);
        } else {
            set_rgba(brush, 255, 255, 255, (42.0 * alpha_mult) as u8);
        }
        unsafe {
            ctx.DrawRoundedRectangle(&up_rr, brush, 1.0, None);
        }

        let txt_c = if hov_unpack {
            (255, 255, 255, (255.0 * alpha_mult) as u8)
        } else {
            (220, 228, 240, (255.0 * alpha_mult) as u8)
        };
        set_rgba(brush, txt_c.0, txt_c.1, txt_c.2, txt_c.3);
        let cy_btn = (unpack_r.top + unpack_r.bottom) * 0.5;
        let gx = unpack_r.left + 16.0;
        for (dx, dy) in [(0.0f32, -4.5f32), (5.5, -4.5), (0.0, 1.0), (5.5, 1.0)] {
            let dot = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: gx + dx,
                    top: cy_btn + dy,
                    right: gx + dx + 3.8,
                    bottom: cy_btn + dy + 3.8,
                },
                radiusX: 1.0,
                radiusY: 1.0,
            };
            unsafe {
                ctx.FillRoundedRectangle(&dot, brush);
            }
        }
        let lbl_rect = D2D_RECT_F {
            left: unpack_r.left + 16.0,
            top: unpack_r.top,
            right: unpack_r.right,
            bottom: unpack_r.bottom,
        };
        let u_txt: Vec<u16> = "Desagrupar".encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &u_txt,
                &self.res.btn_fmt,
                &lbl_rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        let scrollable = self.grid.rows > self.grid.visible_rows;
        if scrollable {
            let prev_box = D2D_RECT_F {
                left: unpack_r.left - 30.0,
                top: unpack_r.top,
                right: unpack_r.left - 4.0,
                bottom: unpack_r.bottom,
            };
            let next_box = D2D_RECT_F {
                left: unpack_r.right + 4.0,
                top: unpack_r.top,
                right: unpack_r.right + 30.0,
                bottom: unpack_r.bottom,
            };
            for (r_box, glyph, enabled, is_h) in [
                (
                    prev_box,
                    "‹",
                    prev_r.is_some(),
                    self.hovered_footer == Some(FooterAction::PrevPage),
                ),
                (
                    next_box,
                    "›",
                    next_r.is_some(),
                    self.hovered_footer == Some(FooterAction::NextPage),
                ),
            ] {
                let p_rr = D2D1_ROUNDED_RECT {
                    rect: r_box,
                    radiusX: 9.0,
                    radiusY: 9.0,
                };
                if is_h && enabled {
                    set_rgba(brush, 96, 165, 250, (72.0 * alpha_mult) as u8);
                } else {
                    set_rgba(brush, 255, 255, 255, (16.0 * alpha_mult) as u8);
                }
                unsafe {
                    ctx.FillRoundedRectangle(&p_rr, brush);
                }
                if enabled {
                    set_rgba(brush, 240, 246, 255, (255.0 * alpha_mult) as u8);
                } else {
                    set_rgba(brush, 148, 163, 184, (115.0 * alpha_mult) as u8);
                }
                let g_utf: Vec<u16> = glyph.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &g_utf,
                        &self.res.btn_fmt,
                        &r_box,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        // Brillo diagonal en "energia"
        if let Some(eased) = sheen_t {
            let sheen_a = ((74.0 * (std::f64::consts::PI * t).sin()) as u8).min(90);
            if sheen_a > 4 {
                let sx =
                    (-w * 0.3 + (w * 1.6) * (eased as f32)).clamp(card_rect.left, card_rect.right);
                set_rgba(brush, 224, 242, 254, sheen_a);
                unsafe {
                    ctx.DrawLine(
                        Vector2 {
                            x: sx + 18.0,
                            y: card_rect.top + 4.0,
                        },
                        Vector2 {
                            x: (sx - 34.0).max(card_rect.left + 4.0),
                            y: card_rect.bottom - 4.0,
                        },
                        brush,
                        28.0,
                        None,
                    );
                }
            }
        }

        unsafe {
            if clip_rect.is_some() {
                ctx.PopAxisAlignedClip();
            }
            ctx.SetTransform(&Matrix3x2::identity());
        }

        let _ = self.surface.end_draw_and_present()?;
        Ok(())
    }

    fn draw_tooltip(&self, idx: usize, hcx: f32, hy1: f32, alpha_mult: f32) {
        let Some((layout, tw, th)) = self.res.tip_layouts.get(idx).and_then(|o| o.as_ref()) else {
            return;
        };
        let w = self.grid.win_w as f32;
        let h = self.grid.win_h as f32;
        let box_w = tw + 20.0;
        let box_h = th + 12.0;
        let tx1 = (hcx - box_w * 0.5).clamp(6.0, (w - box_w - 6.0).max(6.0));
        let ty1 = (hy1 - box_h + 4.0).clamp(4.0, (h - box_h - 4.0).max(4.0));
        let tip_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: tx1,
                top: ty1,
                right: tx1 + box_w,
                bottom: ty1 + box_h,
            },
            radiusX: self.style.tooltip_radius,
            radiusY: self.style.tooltip_radius,
        };

        let ctx = &self.surface.d2d_ctx;
        let brush = &self.res.dyn_brush;
        let tip_a = (255.0 * self.style.tooltip_opacity * alpha_mult).round() as u8;
        set_rgba(
            brush,
            self.style.tooltip_bg.0,
            self.style.tooltip_bg.1,
            self.style.tooltip_bg.2,
            tip_a,
        );
        unsafe {
            ctx.FillRoundedRectangle(&tip_rr, brush);
        }
        set_rgba(
            brush,
            self.style.tooltip_border.0,
            self.style.tooltip_border.1,
            self.style.tooltip_border.2,
            tip_a.min(210),
        );
        unsafe {
            ctx.DrawRoundedRectangle(&tip_rr, brush, 1.0, None);
        }
        set_rgba(
            brush,
            self.style.tooltip_fg.0,
            self.style.tooltip_fg.1,
            self.style.tooltip_fg.2,
            (255.0 * alpha_mult) as u8,
        );
        unsafe {
            ctx.DrawTextLayout(
                Vector2 {
                    x: tx1 + 10.0,
                    y: ty1 + 6.0,
                },
                layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
            );
        }
    }

    fn move_window_if_needed(&mut self, x: i32, y: i32) {
        if (x, y) != self.last_anim_pos {
            self.last_anim_pos = (x, y);
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

impl Drop for GroupFlyout {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn shift_for_side(win_x: i32, win_y: i32, side: &str, shift: f64) -> (i32, i32) {
    let s = shift.round() as i32;
    match side {
        "top" => (win_x, win_y - s),
        "left" => (win_x - s, win_y),
        "right" => (win_x + s, win_y),
        _ => (win_x, win_y + s),
    }
}

fn work_area_for_point(pt: POINT) -> RECT {
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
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

fn build_flyout_resources(
    gfx: &GfxContext,
    surface: &WindowSurface,
    style: &FlyoutStyle,
    grid: &GridMetrics,
    caret_side: &str,
    caret_pos: i32,
    children: &[GroupChildEntry],
) -> Result<FlyoutResources, String> {
    let ctx = &surface.d2d_ctx;
    let rt: ID2D1RenderTarget = ctx
        .cast()
        .map_err(|e| format!("cast ID2D1RenderTarget: {e}"))?;

    let dyn_brush = unsafe {
        ctx.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            None,
        )
    }
    .map_err(|e| format!("CreateSolidColorBrush(flyout): {e}"))?;

    let card_alpha = if style.liquid_glass {
        (style.bg_opacity * 0.76).max(0.02)
    } else {
        style.bg_opacity.max(0.02)
    };
    let (r0, g0, b0, r1, g1, b1) = if style.liquid_glass {
        (
            68.0 / 255.0,
            92.0 / 255.0,
            128.0 / 255.0,
            22.0 / 255.0,
            30.0 / 255.0,
            46.0 / 255.0,
        )
    } else {
        (
            34.0 / 255.0,
            39.0 / 255.0,
            53.0 / 255.0,
            16.0 / 255.0,
            19.0 / 255.0,
            27.0 / 255.0,
        )
    };
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: D2D1_COLOR_F {
                r: r0,
                g: g0,
                b: b0,
                a: card_alpha,
            },
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: D2D1_COLOR_F {
                r: r1,
                g: g1,
                b: b1,
                a: card_alpha,
            },
        },
    ];
    let stop_col =
        unsafe { rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) }
            .map_err(|e| format!("CreateGradientStopCollection: {e}"))?;

    let grad_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
        startPoint: Vector2 {
            x: 0.0,
            y: SHADOW_M as f32,
        },
        endPoint: Vector2 {
            x: 0.0,
            y: (grid.win_h - SHADOW_M) as f32,
        },
    };
    let brush_props = D2D1_BRUSH_PROPERTIES {
        opacity: 1.0,
        transform: Matrix3x2::identity(),
    };
    let card_grad_brush =
        unsafe { rt.CreateLinearGradientBrush(&grad_props, Some(&brush_props), &stop_col) }
            .map_err(|e| format!("CreateLinearGradientBrush: {e}"))?;

    let round_stroke = gfx.create_round_stroke_style()?;
    let caret_geom = build_caret_geometry(gfx, grid.win_w, grid.win_h, caret_side, caret_pos)?;

    let item_fmt = gfx.create_text_format(
        &style.label_font_family,
        style.label_font_size,
        style.label_bold,
        style.label_italic,
    )?;
    let align = match style.label_align.as_str() {
        "left" => DWRITE_TEXT_ALIGNMENT_LEADING,
        "right" => DWRITE_TEXT_ALIGNMENT_TRAILING,
        _ => DWRITE_TEXT_ALIGNMENT_CENTER,
    };
    unsafe {
        let _ = item_fmt.SetTextAlignment(align);
        let _ = item_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = item_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        if let Ok(ellipsis) = gfx.dwrite_factory.CreateEllipsisTrimmingSign(&item_fmt) {
            let trim = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = item_fmt.SetTrimming(&trim, &ellipsis);
        }
    }

    let btn_fmt = gfx.create_text_format("Segoe UI", 12.0, true, false)?;
    unsafe {
        let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = btn_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
    }

    let empty_title_fmt = gfx.create_text_format("Segoe UI", 14.0, true, false)?;
    unsafe {
        let _ = empty_title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = empty_title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }
    let empty_sub_fmt = gfx.create_text_format("Segoe UI", 12.0, false, false)?;
    unsafe {
        let _ = empty_sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = empty_sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    let tip_fmt = gfx.create_text_format(
        &style.label_font_family,
        style.label_font_size,
        style.label_bold,
        style.label_italic,
    )?;
    unsafe {
        let _ = tip_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = tip_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = tip_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
    }

    let line_step = (style.label_font_size * 1.32).max(13.0);
    let max_lbl_w = ((grid.cell_w - 10).max(24)) as f32;
    let max_lbl_h = line_step * (style.label_lines as f32) + 2.0;
    let max_tip_w = ((grid.win_w - 40).clamp(80, 520)) as f32;

    let mut child_layouts = Vec::with_capacity(children.len());
    let mut tip_layouts = Vec::with_capacity(children.len());

    for ch in children {
        let display = if ch.name.trim().is_empty() {
            "App"
        } else {
            ch.name.as_str()
        };
        let utf16: Vec<u16> = display.encode_utf16().collect();
        let layout = unsafe {
            gfx.dwrite_factory
                .CreateTextLayout(&utf16, &item_fmt, max_lbl_w, max_lbl_h)
        }
        .map_err(|e| format!("CreateTextLayout(flyout): {e}"))?;

        let untrimmed = unsafe {
            gfx.dwrite_factory
                .CreateTextLayout(&utf16, &tip_fmt, max_lbl_w, 400.0)
        }
        .ok();
        let mut m_untrimmed = DWRITE_TEXT_METRICS::default();
        let truncated = untrimmed
            .as_ref()
            .and_then(|u| unsafe { u.GetMetrics(&mut m_untrimmed) }.ok())
            .is_some_and(|_| {
                m_untrimmed.height > max_lbl_h + 1.0
                    || m_untrimmed.widthIncludingTrailingWhitespace > max_lbl_w + 0.5
            });

        let tip_entry = if style.show_tooltips && (truncated || !style.show_labels) {
            unsafe {
                gfx.dwrite_factory
                    .CreateTextLayout(&utf16, &tip_fmt, max_tip_w, 300.0)
            }
            .ok()
            .and_then(|tl| {
                let mut tm = DWRITE_TEXT_METRICS::default();
                unsafe { tl.GetMetrics(&mut tm) }.ok()?;
                let tw = tm.width.clamp(24.0, max_tip_w);
                unsafe {
                    let _ = tl.SetMaxWidth(tw + 2.0);
                }
                Some((tl, tw, tm.height.max(12.0)))
            })
        } else {
            None
        };

        child_layouts.push((layout, truncated));
        tip_layouts.push(tip_entry);
    }

    Ok(FlyoutResources {
        dyn_brush,
        card_grad_brush,
        round_stroke,
        caret_geom,
        btn_fmt,
        empty_title_fmt,
        empty_sub_fmt,
        child_layouts,
        tip_layouts,
    })
}

fn build_caret_geometry(
    gfx: &GfxContext,
    win_w: i32,
    win_h: i32,
    side: &str,
    caret_pos: i32,
) -> Result<ID2D1PathGeometry, String> {
    let geom = gfx.create_path_geometry()?;
    let sink = unsafe { geom.Open() }.map_err(|e| format!("PathGeometry::Open: {e}"))?;

    let m = SHADOW_M as f32;
    let c = CARET as f32;
    let cp = caret_pos as f32;
    let cx1 = m;
    let cy1 = m;
    let cx2 = (win_w - SHADOW_M) as f32;
    let cy2 = (win_h - SHADOW_M) as f32;

    let (p0, p1, p2) = match side {
        "top" => (
            Vector2 {
                x: cp - c * 1.3,
                y: cy1 + 1.0,
            },
            Vector2 {
                x: cp + c * 1.3,
                y: cy1 + 1.0,
            },
            Vector2 { x: cp, y: cy1 - c },
        ),
        "left" => (
            Vector2 {
                x: cx1 + 1.0,
                y: cp - c * 1.3,
            },
            Vector2 {
                x: cx1 + 1.0,
                y: cp + c * 1.3,
            },
            Vector2 { x: cx1 - c, y: cp },
        ),
        "right" => (
            Vector2 {
                x: cx2 - 1.0,
                y: cp - c * 1.3,
            },
            Vector2 {
                x: cx2 - 1.0,
                y: cp + c * 1.3,
            },
            Vector2 { x: cx2 + c, y: cp },
        ),
        _ => (
            Vector2 {
                x: cp - c * 1.3,
                y: cy2 - 1.0,
            },
            Vector2 {
                x: cp + c * 1.3,
                y: cy2 - 1.0,
            },
            Vector2 { x: cp, y: cy2 + c },
        ),
    };

    unsafe {
        sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_FILLED);
        sink.AddLines(&[p1, p2]);
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()
            .map_err(|e| format!("GeometrySink::Close: {e}"))?;
    }
    Ok(geom)
}

fn rename_in_config(
    config_path: &Path,
    group_id: &str,
    child_id: Option<&str>,
    name: &str,
) -> Result<(), String> {
    Config::mutate_file(config_path, |root| {
        let items = root
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "items inválido".to_string())?;
        let grp = items
            .iter_mut()
            .find(|it| it.get("id").and_then(|v| v.as_str()) == Some(group_id))
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| "carpeta no encontrada".to_string())?;
        let Some(cid) = child_id else {
            grp.insert("name".to_string(), serde_json::json!(name));
            return Ok(());
        };
        let key = if grp.contains_key("items") {
            "items"
        } else {
            "children"
        };
        let child = grp
            .get_mut(key)
            .and_then(|v| v.as_array_mut())
            .and_then(|a| {
                a.iter_mut()
                    .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(cid))
            })
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| "hijo no encontrado".to_string())?;
        child.insert("name".to_string(), serde_json::json!(name));
        Ok(())
    })
    .map(|_| ())
}

fn add_child_in_config(config_path: &Path, group_id: &str, child: Value) -> Result<(), String> {
    Config::mutate_file(config_path, |root| {
        let items = root
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "items inválido".to_string())?;
        let grp = items
            .iter_mut()
            .find(|it| it.get("id").and_then(|v| v.as_str()) == Some(group_id))
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| "carpeta no encontrada".to_string())?;
        let key = if grp.contains_key("children") && !grp.contains_key("items") {
            "children"
        } else {
            "items"
        };
        let arr = grp
            .entry(key.to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(a) = arr.as_array_mut() {
            a.push(child);
        }
        Ok(())
    })
    .map(|_| ())
}

fn set_appearance_opt(config_path: &Path, key: &str, val: Value) -> Result<(), String> {
    Config::mutate_file(config_path, |root| {
        let obj = root
            .as_object_mut()
            .ok_or_else(|| "Config inválida".to_string())?;
        let app = obj
            .entry("appearance".to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(m) = app.as_object_mut() {
            m.insert(key.to_string(), val);
        }
        Ok(())
    })
    .map(|_| ())
}

/// Fija `icon_path` de la carpeta (o de uno de sus hijos si se indica `child_id`).
fn set_icon_in_config(
    config_path: &Path,
    group_id: &str,
    child_id: Option<&str>,
    icon: &str,
) -> Result<(), String> {
    Config::mutate_file(config_path, |root| {
        let items = root
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "items inválido".to_string())?;
        let grp = items
            .iter_mut()
            .find(|it| it.get("id").and_then(|v| v.as_str()) == Some(group_id))
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| "carpeta no encontrada".to_string())?;
        let Some(cid) = child_id else {
            grp.insert("icon_path".to_string(), serde_json::json!(icon));
            return Ok(());
        };
        let key = if grp.contains_key("items") {
            "items"
        } else {
            "children"
        };
        let child = grp
            .get_mut(key)
            .and_then(|v| v.as_array_mut())
            .and_then(|a| {
                a.iter_mut()
                    .find(|c| c.get("id").and_then(|v| v.as_str()) == Some(cid))
            })
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| "hijo no encontrado".to_string())?;
        child.insert("icon_path".to_string(), serde_json::json!(icon));
        Ok(())
    })
    .map(|_| ())
}

pub fn ungroup_in_config(config_path: &Path, group_id: &str) -> Result<(), String> {
    if group_id.is_empty() {
        return Err("group_id vacío".to_string());
    }
    Config::mutate_file(config_path, |root| {
        let Some(items) = root.get_mut("items").and_then(|v| v.as_array_mut()) else {
            return Ok(());
        };
        if let Some(pos) = items
            .iter()
            .position(|it| it.get("id").and_then(|v| v.as_str()) == Some(group_id))
        {
            let grp = items.remove(pos);
            let children = grp
                .get("items")
                .or_else(|| grp.get("children"))
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            for (offset, ch) in children.into_iter().enumerate() {
                items.insert(pos + offset, ch);
            }
        }
        Ok(())
    })
    .map(|_| ())
}

pub fn extract_child_in_config(
    config_path: &Path,
    group_id: &str,
    child_id: &str,
) -> Result<(), String> {
    if group_id.is_empty() || child_id.is_empty() {
        return Err("IDs inválidos".to_string());
    }
    Config::mutate_file(config_path, |root| {
        let Some(items) = root.get_mut("items").and_then(|v| v.as_array_mut()) else {
            return Ok(());
        };
        let Some(g_pos) = items
            .iter()
            .position(|it| it.get("id").and_then(|v| v.as_str()) == Some(group_id))
        else {
            return Ok(());
        };

        let mut extracted: Option<Value> = None;
        let mut group_empty = false;
        if let Some(g_obj) = items[g_pos].as_object_mut() {
            let key = if g_obj.contains_key("items") {
                "items"
            } else {
                "children"
            };
            if let Some(ch_arr) = g_obj.get_mut(key).and_then(|v| v.as_array_mut()) {
                if let Some(c_pos) = ch_arr
                    .iter()
                    .position(|c| c.get("id").and_then(|v| v.as_str()) == Some(child_id))
                {
                    extracted = Some(ch_arr.remove(c_pos));
                }
                group_empty = ch_arr.is_empty();
            }
        }
        if let Some(ch_val) = extracted {
            if group_empty {
                items[g_pos] = ch_val;
            } else {
                items.insert(g_pos + 1, ch_val);
            }
        }
        Ok(())
    })
    .map(|_| ())
}

pub fn remove_child_in_config(
    config_path: &Path,
    group_id: &str,
    child_id: &str,
) -> Result<(), String> {
    if group_id.is_empty() || child_id.is_empty() {
        return Err("IDs inválidos".to_string());
    }
    Config::mutate_file(config_path, |root| {
        let Some(items) = root.get_mut("items").and_then(|v| v.as_array_mut()) else {
            return Ok(());
        };
        let Some(g_pos) = items
            .iter()
            .position(|it| it.get("id").and_then(|v| v.as_str()) == Some(group_id))
        else {
            return Ok(());
        };

        let mut group_empty = false;
        if let Some(g_obj) = items[g_pos].as_object_mut() {
            let key = if g_obj.contains_key("items") {
                "items"
            } else {
                "children"
            };
            if let Some(ch_arr) = g_obj.get_mut(key).and_then(|v| v.as_array_mut()) {
                if let Some(c_pos) = ch_arr
                    .iter()
                    .position(|c| c.get("id").and_then(|v| v.as_str()) == Some(child_id))
                {
                    ch_arr.remove(c_pos);
                }
                group_empty = ch_arr.is_empty();
            }
        }
        if group_empty {
            items.remove(g_pos);
        }
        Ok(())
    })
    .map(|_| ())
}

fn create_flyout_window(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    input: &mut FlyoutInputState,
) -> Result<HWND, String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let class_name = w!("AliothGroupFlyoutWnd");
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.ok();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(flyout_wnd_proc),
        hInstance: hinst.into(),
        hIcon: HICON::default(),
        hCursor: cursor.unwrap_or_default(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = HSTRING::from("Alioth Group Flyout");
    let state_ptr = (input as *mut FlyoutInputState) as *const c_void;

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class_name,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            Some(state_ptr),
        )
    }
    .map_err(|e| format!("CreateWindowExW(flyout): {e}"))?;

    Ok(hwnd)
}

unsafe extern "system" fn flyout_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut FlyoutInputState;
    if !ptr.is_null() {
        let st = &mut *ptr;
        match msg {
            WM_CREATE => return LRESULT(0),
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                st.mouse_inside = true;
                st.cursor_x = x;
                st.cursor_y = y;
                if !st.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        st.tracking_leave = true;
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                st.mouse_inside = false;
                st.tracking_leave = false;
                st.dirty = true;
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                st.press_pos = Some((x, y, Instant::now()));
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let held = st
                    .press_pos
                    .take()
                    .map(|(_, _, t0)| t0.elapsed().as_secs_f64())
                    .unwrap_or(0.0);
                st.pending_release = Some((x, y, held));
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                st.pending_rclick = Some((x, y));
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                st.wheel_delta += delta;
                st.dirty = true;
                return LRESULT(0);
            }
            _ => {}
        }
    }

    let _ = Duration::ZERO;
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grid_metrics_scales_columns_properly() {
        let g2 = calculate_grid_metrics(2, 56, true, 12.0, 2, 9, 0, 1920, 1080);
        assert_eq!(g2.cols, 2);
        assert_eq!(g2.rows, 1);

        let g5 = calculate_grid_metrics(5, 96, true, 23.0, 2, 17, 0, 2736, 1728);
        assert_eq!(g5.cols, 4);
        assert_eq!(g5.rows, 2);
        assert!(g5.win_w > g5.card_w);
    }

    #[test]
    fn group_mutations_preserve_config_and_modify_items() {
        let tmp =
            std::env::temp_dir().join(format!("alioth_flyout_test_{}.json", std::process::id()));
        let initial = json!({
            "general": {"autohide": true},
            "items": [
                {
                    "id": "grp1",
                    "type": "group",
                    "name": "Carpeta",
                    "items": [
                        {"id": "c1", "type": "app", "name": "Uno"},
                        {"id": "c2", "type": "app", "name": "Dos"}
                    ]
                }
            ]
        });
        std::fs::write(&tmp, serde_json::to_string_pretty(&initial).unwrap()).unwrap();

        extract_child_in_config(&tmp, "grp1", "c1").unwrap();
        let after_ext = Config::load(&tmp).unwrap();
        assert_eq!(after_ext.items().len(), 2);
        assert_eq!(
            after_ext.items()[1].get("id").and_then(|v| v.as_str()),
            Some("c1")
        );

        ungroup_in_config(&tmp, "grp1").unwrap();
        let after_ungrp = Config::load(&tmp).unwrap();
        assert_eq!(after_ungrp.items().len(), 2);
        assert_eq!(
            after_ungrp.items()[0].get("id").and_then(|v| v.as_str()),
            Some("c2")
        );

        let _ = std::fs::remove_file(&tmp);
    }
}
