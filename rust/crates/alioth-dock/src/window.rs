use crate::autohide::{
    set_dock_topmost, AutohideController, TIMER_AUTOHIDE_WATCH_ID, WM_APP_EDGE_TRIGGER,
};
use crate::clock::{draw_dock_clock, is_analog_style, normalize_clock_style, ClockStyleSpec};
use crate::desktop_groups::{
    DesktopGroupsController, WM_APP_DESKTOP_GROUP_CLOSE_POPUP, WM_APP_DESKTOP_GROUP_OPEN_POPUP,
};
use crate::desktop_widgets::{DesktopWidgetsController, SharedWidgetRuntime};
use crate::effects::{
    draw_over_icon, draw_under_icon, launch_effect_duration, set_rgba, EffectManager,
    ItemEffectPose, LaunchEffectKind,
};
use crate::flyout::{
    ungroup_in_config, FlyoutEvent, GroupFlyout, TIMER_FLYOUT_WATCH_ID, TIMER_GROUP_HOVER_ID,
};
use crate::gfx::{parse_hex_color, parse_hex_rgb, GfxContext};
use crate::hotkeys::{HotkeyManager, HOTKEY_LAUNCHPAD_ID, HOTKEY_SPOTLIGHT_ID};
use crate::icon_extract;
use crate::icons::{
    draw_action_vector_icon, draw_battery_icon, load_dock_items, reload_bitmaps, BatteryCache,
    DockItemEntry,
};
use crate::launch::{execute_item, open_file_location, open_start_menu, shell_exec};
use crate::launchpad::{
    LaunchpadController, LaunchpadMode, WM_APP_LAUNCHPAD_CLOSE, WM_APP_LAUNCHPAD_ICON,
};
use crate::layout::{
    compute_fit_scale, DockPosition, ItemKind, LayoutConfig, LayoutItem, RectF, WaveAnimator,
};
use crate::media_capsule::{MediaCapsuleController, WM_APP_MEDIA_UPDATE};
use crate::menu::{prompt_text_modal, show_dock_menu, MenuEntry, MenuTheme, MenuTile};
use crate::preview::{
    PreviewEvent, WindowPreviewFlyout, TIMER_PREVIEW_HOVER_ID, TIMER_PREVIEW_WATCH_ID,
};
use crate::running_windows::{
    activate_window, combine_pinned_and_dynamic, draw_running_indicator, match_item_windows,
    RunningWindowsScanner,
};
use crate::settings_server::{
    self, WM_APP_OPEN_SETTINGS, WM_APP_PREVIEW_EFFECT, WM_APP_RELOAD_CONFIG, WM_APP_REVEAL_DOCK,
};
use crate::side_panels::{
    PanelSide, SidePanelsController, WM_APP_PREVIEW_SIDE_PANEL_ZONE, WM_APP_SIDE_PANEL_CLOSE,
    WM_APP_SIDE_PANEL_LEFT_TRIGGER, WM_APP_SIDE_PANEL_RIGHT_TRIGGER, WM_APP_TEST_SIDE_PANEL,
};
use crate::spotlight::{SpotlightController, WM_APP_SPOTLIGHT_CLOSE, WM_APP_SPOTLIGHT_ICON};
use crate::time_alerts::{WM_ALERT_TRAY_MAX, WM_ALERT_TRAY_MIN};
use crate::wallpaper_layer::WallpaperController;
use alioth_core::config::Config;
use alioth_core::paths::app_dir;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRectRgn, CreateRoundRectRgn, DeleteObject, GetMonitorInfoW,
    MonitorFromPoint, ScreenToClient, SetWindowRgn, ValidateRect, HRGN, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
    GetWindowLongPtrW, KillTimer, LoadCursorW, PeekMessageW, PostMessageW, PostQuitMessage,
    RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, IDC_ARROW, PM_REMOVE,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOWNOACTIVATE, WM_APP, WM_CAPTURECHANGED, WM_CLOSE,
    WM_CREATE, WM_DESTROY, WM_DROPFILES, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE,
    WM_PAINT, WM_QUIT, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_numerics::Vector2;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_HOTKEY: u32 = 0x0312;
const WM_DISPLAYCHANGE: u32 = 0x007E;
pub const WM_APP_TEST_SPOTLIGHT: u32 = WM_APP + 7;
pub const WM_APP_TEST_LAUNCHPAD: u32 = WM_APP + 8;
const TIMER_CLOCK_ID: usize = 1;
const TIMER_SHOW_DESKTOP_Z_ID: usize = 5;
const TIMER_SHELL_RESCAN_ID: usize = 8;

const CMD_OPEN_ITEM: usize = 1001;
const CMD_RUN_ADMIN: usize = 1002;
const CMD_OPEN_LOCATION: usize = 1003;
const CMD_PICK_ICON: usize = 1004;
const CMD_UNGROUP_FOLDER: usize = 1005;
const CMD_REMOVE_ITEM: usize = 1006;
const CMD_ACTIVATE_WIN: usize = 1010;
const CMD_CLOSE_ALL_WINS: usize = 1011;
const CMD_PIN_DYNAMIC: usize = 1012;
const CMD_OPEN_SETTINGS: usize = 1020;
const CMD_EXIT: usize = 1021;
const CMD_TOGGLE_LOCKED: usize = 1022;
const CMD_TOGGLE_OPEN_WINDOWS: usize = 1023;
const CMD_OPEN_SPOTLIGHT: usize = 1024;
const CMD_OPEN_LAUNCHPAD: usize = 1025;
const CMD_ADD_SEPARATOR: usize = 1030;
const CMD_ADD_CLOCK: usize = 1031;
const CMD_ADD_BATTERY: usize = 1032;
const CMD_POS_BOTTOM: usize = 1040;
const CMD_POS_TOP: usize = 1041;
const CMD_POS_LEFT: usize = 1042;
const CMD_POS_RIGHT: usize = 1043;
const CMD_CLK_24H: usize = 1050;
const CMD_CLK_SECONDS: usize = 1051;
const CMD_CLK_DATE: usize = 1052;
const CMD_CLK_STYLE_BASE: usize = 1100;
const CMD_BAT_STYLE_BASE: usize = 1200;
const CMD_PICK_ICON_FILE: usize = 2001;
const CMD_SHARE_COPY_PATH: usize = 2002;
const CMD_SHARE_PROPERTIES: usize = 2003;
const CMD_ICON_NORMALIZE: usize = 2004;
const CMD_ICON_SCALE_UP: usize = 2005;
const CMD_ICON_SCALE_DOWN: usize = 2006;
const CMD_STD_ALL: usize = 2007;
const CMD_RESTORE_ICON: usize = 2008;
const CMD_RENAME_ITEM: usize = 2009;
const CMD_INSERT_SEPARATOR: usize = 2010;
const CMD_MOVE_NEW_FOLDER: usize = 2011;
const CMD_POWER_OPTIONS: usize = 2012;
const CMD_DATETIME_SETTINGS: usize = 2013;
const CMD_ADD_FILE: usize = 2014;
const CMD_ADD_FOLDER: usize = 2015;
const CMD_ADD_POWER_FOLDER: usize = 2016;
const CMD_ICON_SCALE_BASE: usize = 2100;
const CMD_MOVE_BASE: usize = 2200;
const CMD_GROUP_ACT_BASE: usize = 2300;
const CMD_ADD_BUTTON_BASE: usize = 2400;
const CMD_WINACT_BASE: usize = 2500;
const CMD_OWP_BASE: usize = 2600;
const CMD_CLK_ASPECT_BASE: usize = 2700;
const CMD_CLK_SCALE_BASE: usize = 2710;
const CMD_CHOOSE_WIN: usize = 2017;
const CMD_KILL_PROC: usize = 2018;
const CMD_SHARE_MAIL: usize = 2019;
const CMD_CLK_BOLD: usize = 2020;
const CMD_CLK_ITALIC: usize = 2021;
const CMD_CLK_FONT_BASE: usize = 2720;
const CMD_CLK_FSCALE_BASE: usize = 2740;

const CLOCK_FONTS: &[&str] = &[
    "Segoe UI",
    "Calibri",
    "Arial",
    "Consolas",
    "Georgia",
    "Trebuchet MS",
    "Verdana",
];
const CLOCK_FONT_SCALES: &[(f64, &str)] = &[
    (0.80, "Letras 80%"),
    (1.0, "Letras 100%"),
    (1.20, "Letras 120%"),
    (1.40, "Letras 140%"),
];

const ICON_SCALE_PRESETS: &[u32] = &[80, 90, 100, 110, 120];
const OWP_VALUES: &[&str] = &["left", "center", "right"];
const CLOCK_ASPECTS: &[(&str, &str)] = &[
    ("1_1", "Cuadrado (1:1)"),
    ("4_3", "Compacto (4:3)"),
    ("5_3", "Horizontal (5:3)"),
    ("2_1", "Panorámico (2:1)"),
];
const CLOCK_SCALES: &[(f64, &str)] = &[
    (0.80, "Compacto (80%)"),
    (1.0, "Estándar (100%)"),
    (1.15, "Grande (115%)"),
    (1.30, "Extra Grande (130%)"),
];

/// Botones de sistema añadibles al Dock: (action_type, etiqueta del menú, nombre del botón).
const DOCK_BUTTONS: &[(&str, &str, &str)] = &[
    (
        "app_launcher",
        "Botón: Lanzador de Apps (Inicio)",
        "Aplicaciones",
    ),
    ("spotlight", "Botón: Spotlight Universal", "Spotlight"),
    (
        "launchpad",
        "Botón: Launchpad Pantalla Completa",
        "Launchpad",
    ),
    ("dock_settings", "Botón: Ajustes del Dock", "Ajustes Dock"),
    ("dock_exit", "Botón: Detener Dockbar", "Detener Dock"),
];

/// Acciones de Windows (action_type, etiqueta, nombre corto, peligrosa); `None` = separador.
type WinAction = Option<(&'static str, &'static str, &'static str, bool)>;
const WIN_ACTIONS: &[WinAction] = &[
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

const CLOCK_STYLES: &[(&str, &str)] = &[
    ("cristal", "Cristal"),
    ("glass_split", "Doble Columna"),
    ("flip", "Flip Retro"),
    ("neon", "Neón"),
    ("minimal", "Minimal"),
    ("pill", "Píldora"),
    ("led", "LED Estudio"),
    ("analog", "Analógico Oscuro"),
    ("analog_light", "Analógico Suizo"),
    ("analog_gold", "Analógico Dorado"),
    ("analog_minimal", "Analógico Minimal"),
    ("neon_ring", "Anillo Neón"),
];

const BATTERY_STYLES: &[(&str, &str)] = &[
    ("ring", "Anillo"),
    ("bar", "Barra"),
    ("pill", "Píldora"),
    ("minimal", "Minimal"),
];

struct GeneralPolicy {
    position: DockPosition,
    autohide: bool,
    autohide_delay: f64,
    edge_trigger_thickness: i32,
    locked: bool,
    show_open_windows: bool,
    open_windows_position: String,
    show_widgets_on_dock_hover: bool,
}

impl GeneralPolicy {
    fn from_config(cfg: &Config) -> Self {
        let position = DockPosition::parse(cfg.get_str("general", "position", "bottom"));
        let ow_raw = cfg
            .get_str("general", "open_windows_position", "right")
            .trim()
            .to_ascii_lowercase();
        let open_windows_position = match ow_raw.as_str() {
            "left" | "center" | "right" => ow_raw,
            _ => "right".to_string(),
        };
        Self {
            position,
            autohide: cfg.get_bool("general", "autohide", true),
            autohide_delay: cfg
                .get_f64("general", "autohide_delay", 1.2)
                .clamp(0.15, 10.0),
            edge_trigger_thickness: cfg
                .get_i64("general", "edge_trigger_thickness", 4)
                .clamp(1, 16) as i32,
            locked: cfg.get_bool("general", "locked", false),
            show_open_windows: cfg.get_bool("general", "show_open_windows", false),
            open_windows_position,
            show_widgets_on_dock_hover: cfg.get_bool("general", "show_widgets_on_dock_hover", true),
        }
    }
}

struct AppearanceStyle {
    layout_cfg: LayoutConfig,
    edge_offset: i32,
    bg_color: D2D1_COLOR_F,
    bg_opacity: f32,
    border_enabled: bool,
    border_color: D2D1_COLOR_F,
    border_rgb: (u8, u8, u8),
    border_width: f32,
    border_style: String,
    round_all_corners: bool,
    standardize_icon_sizes: bool,
    show_running_indicators: bool,
    indicator_style: String,
    indicator_color: String,
    indicator_size: f32,
    show_labels: bool,
    label_bg: D2D1_COLOR_F,
    label_border: D2D1_COLOR_F,
    label_fg: D2D1_COLOR_F,
    label_font_family: String,
    label_font_size: f32,
    label_bold: bool,
    label_italic: bool,
    separator_color: D2D1_COLOR_F,
    separator_rgb: (u8, u8, u8),
    separator_width: f32,
    separator_style: String,
    clock_style: String,
    clock_24h: bool,
    clock_seconds: bool,
    clock_show_date: bool,
    clock_color_rgb: (u8, u8, u8),
    clock_font_family: String,
    clock_font_scale: f32,
    clock_font_bold: bool,
    clock_font_italic: bool,
    battery_style: String,
    menu_theme: MenuTheme,
    effect_duration: f64,
    effect_base_rgb: (u8, u8, u8),
    effect_hi_rgb: (u8, u8, u8),
}

impl AppearanceStyle {
    fn from_config(cfg: &Config, position: DockPosition) -> Self {
        let base_icon_size = cfg.get_f64("appearance", "base_icon_size", 96.0).max(24.0);
        let max_zoom = cfg.get_f64("appearance", "max_zoom", 1.85).max(1.0);
        let wave_radius = cfg.get_f64("appearance", "wave_radius", 140.0).max(24.0);
        let icon_spacing = cfg.get_f64("appearance", "icon_spacing", 15.0).max(0.0);
        let pad_x = cfg.get_f64("appearance", "dock_padding_x", 16.0).max(4.0);
        let pad_y = cfg.get_f64("appearance", "dock_padding_y", 8.0).max(2.0);
        let bg_scale = cfg
            .get_f64("appearance", "dock_bg_scale", 1.0)
            .clamp(0.4, 1.5);
        let bg_tilt = cfg
            .get_f64("appearance", "dock_bg_tilt", 0.0)
            .clamp(0.0, 40.0);
        let corner_radius = cfg.get_f64("appearance", "corner_radius", 24.0).max(0.0);
        let edge_offset = cfg.get_i64("appearance", "edge_offset", 0).clamp(0, 120) as i32;

        let bg_hex = cfg.get_str("appearance", "bg_color", "#1e222d");
        let bg_opacity = cfg
            .get_f64("appearance", "bg_opacity", 0.78)
            .clamp(0.05, 1.0) as f32;
        let border_enabled = cfg.get_bool("appearance", "border_enabled", true);
        let border_hex = cfg.get_str("appearance", "border_color", "#ffffff");
        let border_opacity = cfg
            .get_f64("appearance", "border_opacity", 0.24)
            .clamp(0.0, 1.0) as f32;
        let border_width = cfg
            .get_f64("appearance", "border_width", 1.0)
            .clamp(1.0, 6.0) as f32;
        let border_style = cfg
            .get_str("appearance", "border_style", "solid")
            .trim()
            .to_ascii_lowercase();
        let round_all_corners = cfg.get_bool("appearance", "round_all_corners", true);
        let standardize_icon_sizes = cfg.get_bool("appearance", "standardize_icon_sizes", false);

        let show_running_indicators = cfg.get_bool("appearance", "show_running_indicators", true);
        let indicator_style = cfg
            .get_str("appearance", "indicator_style", "dot")
            .trim()
            .to_ascii_lowercase();
        let indicator_color = cfg
            .get_str("appearance", "indicator_color", "#60a5fa")
            .to_string();
        let indicator_size = cfg
            .get_f64("appearance", "indicator_size", 4.0)
            .clamp(3.0, 12.0) as f32;

        let show_labels = cfg.get_bool("appearance", "show_labels", true);
        let lbl_bg_hex = cfg.get_str("appearance", "label_bg", "#121318");
        let lbl_bg_op = cfg
            .get_f64("appearance", "label_bg_opacity", 0.90)
            .clamp(0.0, 1.0) as f32;
        let lbl_fg_hex = cfg.get_str("appearance", "label_fg", "#ffffff");
        let label_font_family = cfg
            .get_str("appearance", "label_font_family", "Segoe UI")
            .to_string();
        let label_font_size = cfg
            .get_f64("appearance", "label_font_size", 27.0)
            .clamp(8.0, 36.0) as f32;
        let label_bold = cfg.get_bool("appearance", "label_bold", true);
        let label_italic = cfg.get_bool("appearance", "label_italic", false);

        let sep_hex = cfg.get_str("appearance", "separator_color", "#ffffff");
        let sep_op = cfg
            .get_f64("appearance", "separator_opacity", 0.32)
            .clamp(0.05, 1.0) as f32;
        let separator_width = cfg
            .get_f64("appearance", "separator_width", 2.0)
            .clamp(1.0, 6.0) as f32;
        let separator_style = cfg
            .get_str("appearance", "separator_style", "solid")
            .trim()
            .to_ascii_lowercase();

        let clock_style =
            normalize_clock_style(cfg.get_str("appearance", "dock_clock_style", "cristal"))
                .to_string();
        let clock_24h = cfg.get_bool("appearance", "dock_clock_24h", true);
        let clock_seconds = cfg.get_bool("appearance", "dock_clock_seconds", false);
        let clock_show_date = cfg.get_bool("appearance", "dock_clock_show_date", false);
        let clock_color_rgb =
            parse_hex_rgb(cfg.get_str("appearance", "dock_clock_color", "#f8fafc"));
        let clock_font_family = cfg
            .get_str("appearance", "dock_clock_font_family", "Segoe UI")
            .to_string();
        let clock_font_scale = cfg
            .get_f64("appearance", "dock_clock_font_scale", 1.0)
            .clamp(0.6, 1.8) as f32;
        let clock_font_bold = cfg.get_bool("appearance", "dock_clock_font_bold", true);
        let clock_font_italic = cfg.get_bool("appearance", "dock_clock_font_italic", false);
        let battery_style = cfg
            .get_str("appearance", "dock_battery_style", "ring")
            .to_string();

        let effect_duration = launch_effect_duration(cfg);
        let (er, eg, eb) =
            parse_hex_rgb(cfg.get_str("appearance", "launch_effect_color", "#0078d4"));
        let effect_hi_rgb = (
            er.saturating_add(55),
            eg.saturating_add(115),
            eb.saturating_add(45),
        );

        Self {
            layout_cfg: LayoutConfig {
                base_icon_size,
                max_zoom,
                wave_radius,
                icon_spacing,
                pad_x,
                pad_y,
                bg_scale,
                bg_tilt,
                corner_radius,
                position,
            },
            edge_offset,
            bg_color: parse_hex_color(bg_hex, bg_opacity.max(0.02)),
            bg_opacity,
            border_enabled,
            border_color: parse_hex_color(border_hex, border_opacity),
            border_rgb: parse_hex_rgb(border_hex),
            border_width,
            border_style,
            round_all_corners,
            standardize_icon_sizes,
            show_running_indicators,
            indicator_style,
            indicator_color,
            indicator_size,
            show_labels,
            label_bg: parse_hex_color(lbl_bg_hex, lbl_bg_op),
            label_border: D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 0.22 * lbl_bg_op,
            },
            label_fg: parse_hex_color(lbl_fg_hex, 1.0),
            label_font_family,
            label_font_size,
            label_bold,
            label_italic,
            separator_color: parse_hex_color(sep_hex, sep_op),
            separator_rgb: parse_hex_rgb(sep_hex),
            separator_width,
            separator_style,
            clock_style,
            clock_24h,
            clock_seconds,
            clock_show_date,
            clock_color_rgb,
            clock_font_family,
            clock_font_scale,
            clock_font_bold,
            clock_font_italic,
            battery_style,
            menu_theme: MenuTheme::from_config(cfg),
            effect_duration,
            effect_base_rgb: (er, eg, eb),
            effect_hi_rgb,
        }
    }

    fn needs_1s_clock_timer(&self) -> bool {
        self.clock_seconds || is_analog_style(&self.clock_style)
    }
}

struct RenderResources {
    pill_bg: ID2D1SolidColorBrush,
    pill_border: ID2D1SolidColorBrush,
    separator: ID2D1SolidColorBrush,
    label_bg: ID2D1SolidColorBrush,
    label_border: ID2D1SolidColorBrush,
    label_fg: ID2D1SolidColorBrush,
    placeholder_bg: ID2D1SolidColorBrush,
    placeholder_border: ID2D1SolidColorBrush,
    placeholder_fg: ID2D1SolidColorBrush,
    fx_brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    border_dash_stroke: Option<ID2D1StrokeStyle>,
    sep_dash_stroke: Option<ID2D1StrokeStyle>,
    label_text_format: IDWriteTextFormat,
    last_label_layout: Option<(String, IDWriteTextLayout, f64, f64)>,
    clock_formats: HashMap<(u32, bool), IDWriteTextFormat>,
    placeholder_formats: HashMap<u32, IDWriteTextFormat>,
}

impl RenderResources {
    fn new(gfx: &GfxContext, style: &AppearanceStyle) -> Result<Self, String> {
        let ctx = &gfx.d2d_ctx;
        let brush = |c: &D2D1_COLOR_F| -> Result<ID2D1SolidColorBrush, String> {
            unsafe { ctx.CreateSolidColorBrush(c, None) }
                .map_err(|e| format!("CreateSolidColorBrush: {e}"))
        };

        let ph_bg_c = D2D1_COLOR_F {
            r: 0.16,
            g: 0.20,
            b: 0.29,
            a: 0.85,
        };
        let ph_border_c = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 0.25,
        };
        let ph_fg_c = D2D1_COLOR_F {
            r: 0.94,
            g: 0.96,
            b: 0.99,
            a: 0.95,
        };

        let label_text_format = gfx.create_text_format(
            &style.label_font_family,
            style.label_font_size,
            style.label_bold,
            style.label_italic,
        )?;
        let round_stroke = gfx.create_round_stroke_style()?;
        let border_dash_stroke = if matches!(style.border_style.as_str(), "dashed" | "dotted") {
            gfx.create_dashed_stroke_style(&style.border_style).ok()
        } else {
            None
        };
        let sep_dash_stroke = if matches!(style.separator_style.as_str(), "dashed" | "dotted") {
            gfx.create_dashed_stroke_style(&style.separator_style).ok()
        } else {
            None
        };

        Ok(Self {
            pill_bg: brush(&style.bg_color)?,
            pill_border: brush(&style.border_color)?,
            separator: brush(&style.separator_color)?,
            label_bg: brush(&style.label_bg)?,
            label_border: brush(&style.label_border)?,
            label_fg: brush(&style.label_fg)?,
            placeholder_bg: brush(&ph_bg_c)?,
            placeholder_border: brush(&ph_border_c)?,
            placeholder_fg: brush(&ph_fg_c)?,
            fx_brush: brush(&ph_fg_c)?,
            round_stroke,
            border_dash_stroke,
            sep_dash_stroke,
            label_text_format,
            last_label_layout: None,
            clock_formats: HashMap::new(),
            placeholder_formats: HashMap::new(),
        })
    }

    fn get_placeholder_format(
        &mut self,
        gfx: &GfxContext,
        size_px: u32,
    ) -> Option<IDWriteTextFormat> {
        if !self.placeholder_formats.contains_key(&size_px) {
            if self.placeholder_formats.len() >= 64 {
                self.placeholder_formats.clear();
            }
            if let Ok(fmt) = gfx.create_text_format("Segoe UI", size_px as f32, true, false) {
                unsafe {
                    let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                }
                self.placeholder_formats.insert(size_px, fmt);
            }
        }
        self.placeholder_formats.get(&size_px).cloned()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RegionMode {
    RestPill(i32, i32, i32, i32),
    Expanded(i32, i32, i32, i32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DropTarget {
    Reorder(usize),
    MergeInto(usize),
}

struct DragState {
    src_disp_idx: usize,
    src_pinned_idx: usize,
    is_app: bool,
    cursor_x: f64,
    cursor_y: f64,
    target: Option<DropTarget>,
}

struct WindowInputState {
    shell_hook_msg: u32,
    mouse_inside: bool,
    mouse_entered: bool,
    mouse_left: bool,
    tracking_leave: bool,
    cursor_local_x: Option<f64>,
    cursor_local_y: Option<f64>,
    lbtn_down_at: Option<(f64, f64)>,
    lbtn_is_down: bool,
    capture_lost: bool,
    pending_click: Option<(f64, f64)>,
    pending_context_menu: Option<(f64, f64)>,
    pending_dropped_files: Vec<(String, POINT)>,
    dirty: bool,
    clock_tick: bool,
    autohide_watch_tick: bool,
    group_hover_tick: bool,
    flyout_watch_tick: bool,
    preview_hover_tick: bool,
    preview_watch_tick: bool,
    shell_rescan_tick: bool,
    show_desktop_z_tick: bool,
    reload_config: bool,
    preview_effect: bool,
    reveal_dock: bool,
    open_settings: bool,
    edge_triggered: bool,
    toggle_spotlight: bool,
    toggle_launchpad: bool,
    close_spotlight: bool,
    poll_spotlight_icons: bool,
    close_launchpad: bool,
    poll_launchpad_icons: bool,
    media_update: bool,
    display_changed: bool,
    side_panel_trigger: Option<(PanelSide, Option<usize>)>,
    side_panel_close: Option<PanelSide>,
    side_panel_test: Option<PanelSide>,
    side_panel_preview: Option<PanelSide>,
    group_popup_open: Option<usize>,
    group_popup_close: bool,
    pending_shell_hook: Option<usize>,
    time_alert_tray_clicks: Vec<(u32, u32)>,
}

fn compute_window_bounds(
    style: &AppearanceStyle,
    position: DockPosition,
    y_offset: i32,
) -> (i32, i32, i32, i32) {
    let (mon, work) = primary_monitor_and_work_area();
    let base_rect = if y_offset != 0 { work } else { mon };
    let mon_w = (base_rect.right - base_rect.left).max(400);
    let mon_h = (base_rect.bottom - base_rect.top).max(300);
    let label_reserve = if style.show_labels {
        f64::from(style.label_font_size) * 1.6 + 34.0
    } else {
        28.0
    };

    if y_offset >= 1500 {
        // Modo off-screen E2E: siempre mantiene la ventana debajo del monitor visible para no estorbar
        let win_h = (style.layout_cfg.base_icon_size * style.layout_cfg.max_zoom
            + label_reserve
            + style.layout_cfg.pad_y * 2.0)
            .ceil() as i32;
        if position.is_vertical() {
            let side_w = (style.layout_cfg.base_icon_size * style.layout_cfg.max_zoom
                + style.layout_cfg.pad_y * 2.0
                + 180.0)
                .ceil()
                .min(480.0) as i32;
            let win_x = if position == DockPosition::Left {
                mon.left + style.edge_offset
            } else {
                mon.right - side_w - style.edge_offset
            };
            return (win_x, work.bottom - win_h - y_offset, side_w, mon_h);
        }
        return (base_rect.left, work.bottom - win_h - y_offset, mon_w, win_h);
    }

    if position.is_vertical() {
        let side_w = (style.layout_cfg.base_icon_size * style.layout_cfg.max_zoom
            + style.layout_cfg.pad_y * 2.0
            + 190.0)
            .ceil()
            .min((mon_w as f64 * 0.45).max(220.0)) as i32;
        let win_x = if position == DockPosition::Left {
            mon.left + style.edge_offset
        } else {
            mon.right - side_w - style.edge_offset
        };
        (win_x, mon.top, side_w, mon_h)
    } else {
        let win_h = (style.layout_cfg.base_icon_size * style.layout_cfg.max_zoom
            + label_reserve
            + style.layout_cfg.pad_y * 2.0)
            .ceil() as i32;
        let win_x = base_rect.left;
        let win_y = if y_offset != 0 {
            work.bottom - win_h - y_offset
        } else if position == DockPosition::Top {
            mon.top + 32 + style.edge_offset
        } else {
            mon.bottom - win_h - style.edge_offset
        };
        (win_x, win_y, mon_w, win_h)
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

pub fn run_dock(
    mut cfg: Config,
    y_offset: i32,
    start_settings_server: bool,
    open_settings_on_start: bool,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let mut policy = GeneralPolicy::from_config(&cfg);
    let mut style = AppearanceStyle::from_config(&cfg, policy.position);
    let (mut win_x, mut win_y, mut win_w, mut win_h) =
        compute_window_bounds(&style, policy.position, y_offset);
    let mut last_cfg_mtime = file_mtime(cfg.path());
    let mut last_items_sig = compute_items_reload_sig(&cfg, &style, &policy);

    let mut input = Box::new(WindowInputState {
        shell_hook_msg: 0,
        mouse_inside: false,
        mouse_entered: false,
        mouse_left: false,
        tracking_leave: false,
        cursor_local_x: None,
        cursor_local_y: None,
        lbtn_down_at: None,
        lbtn_is_down: false,
        capture_lost: false,
        pending_click: None,
        pending_context_menu: None,
        pending_dropped_files: Vec::new(),
        dirty: true,
        clock_tick: false,
        autohide_watch_tick: false,
        group_hover_tick: false,
        flyout_watch_tick: false,
        preview_hover_tick: false,
        preview_watch_tick: false,
        shell_rescan_tick: false,
        show_desktop_z_tick: false,
        reload_config: false,
        preview_effect: false,
        reveal_dock: false,
        open_settings: false,
        edge_triggered: false,
        toggle_spotlight: false,
        toggle_launchpad: false,
        close_spotlight: false,
        poll_spotlight_icons: false,
        close_launchpad: false,
        poll_launchpad_icons: false,
        media_update: false,
        display_changed: false,
        side_panel_trigger: None,
        side_panel_close: None,
        side_panel_test: None,
        side_panel_preview: None,
        group_popup_open: None,
        group_popup_close: false,
        pending_shell_hook: None,
        time_alert_tray_clicks: Vec::new(),
    });

    let hwnd = create_dock_window(win_x, win_y, win_w, win_h, &mut input)?;
    unsafe {
        DragAcceptFiles(hwnd, true);
    }
    let notify_hwnd = hwnd.0 as usize;
    let own_pid = std::process::id();
    log(&format!(
        "[Window] Ventana creada ({win_w}x{win_h} en {win_x},{win_y}, pos={})",
        policy.position.as_str()
    ));

    let mut autohide = AutohideController::new(hwnd, policy.autohide, y_offset);
    input.shell_hook_msg = autohide.shell_hook_msg();
    let _hotkeys = if y_offset < 1500 {
        Some(HotkeyManager::register(hwnd, log))
    } else {
        None
    };

    if start_settings_server {
        match settings_server::ensure_started(cfg.path(), notify_hwnd) {
            Ok(srv) => log(&format!(
                "[Settings] Servidor HTTP iniciado en http://127.0.0.1:{}/",
                srv.port()
            )),
            Err(e) => log(&format!("[Settings] Error iniciando servidor HTTP: {e}")),
        }
    }
    if open_settings_on_start {
        match settings_server::open_settings_ui(cfg.path(), notify_hwnd, None, None, None) {
            Ok(port) => log(&format!(
                "[Settings] Panel abierto al inicio en http://127.0.0.1:{port}/"
            )),
            Err(e) => log(&format!("[Settings] Error abriendo panel al inicio: {e}")),
        }
    }

    let mut gfx = GfxContext::new(hwnd, win_w as u32, win_h as u32)?;
    let mut res = RenderResources::new(&gfx, &style)?;
    log("[Gfx] Direct3D11 + Direct2D + DirectComposition inicializados");

    let mut scanner = RunningWindowsScanner::new();
    scanner.scan(own_pid);

    let pinned_items = load_dock_items(
        &cfg,
        &gfx.d2d_ctx,
        style.layout_cfg.base_icon_size,
        style.layout_cfg.max_zoom,
        log,
    );
    let dyn_items = if policy.show_open_windows {
        scanner.build_dynamic_items(
            &pinned_items,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            log,
        )
    } else {
        Vec::new()
    };
    let (mut items, mut disp_to_pinned) = combine_pinned_and_dynamic(
        pinned_items,
        dyn_items,
        policy.show_open_windows,
        &policy.open_windows_position,
    );
    log(&format!("[Items] Cargados {} elementos", items.len()));

    let mut layout_items: Vec<LayoutItem> = items.iter().map(|it| it.layout.clone()).collect();
    let mut animator = WaveAnimator::new(layout_items.len(), style.layout_cfg.base_icon_size);
    let (mut expanded_bounds, mut rest_pill) =
        compute_expanded_region_bounds(&layout_items, &style.layout_cfg, win_w, win_h);
    let mut last_region: Option<RegionMode> = None;

    let mut effect_mgr = EffectManager::new();
    let mut battery_cache = BatteryCache::new();
    let mut active_flyout: Option<GroupFlyout> = None;
    let mut active_preview: Option<WindowPreviewFlyout> = None;
    let mut spotlight = SpotlightController::new();
    let mut launchpad = LaunchpadController::new();
    let mut media_capsule = MediaCapsuleController::new();
    let mut wallpaper = WallpaperController::new();
    let mut widget_runtime = SharedWidgetRuntime::new();
    let mut side_panels = SidePanelsController::new();
    let mut desktop_widgets = DesktopWidgetsController::new();
    let mut desktop_groups = DesktopGroupsController::new();
    wallpaper.sync(&gfx, &cfg, y_offset, log);
    side_panels.sync(
        &gfx,
        &cfg,
        hwnd,
        cfg.path(),
        &mut widget_runtime,
        y_offset,
        log,
    );
    let hosted_widgets = side_panels.hosted_widget_ids();
    desktop_widgets.sync(
        &gfx,
        &cfg,
        hwnd,
        cfg.path(),
        &hosted_widgets,
        &mut widget_runtime,
        y_offset,
        log,
    );
    desktop_groups.sync(
        &gfx,
        &cfg,
        hwnd,
        cfg.path(),
        &mut widget_runtime,
        y_offset,
        log,
    );
    media_capsule.sync(
        &gfx,
        &cfg,
        hwnd,
        pill_screen_rect(win_x, win_y, rest_pill),
        policy.position,
        y_offset,
        log,
    );
    let mut hover_group_candidate: Option<usize> = None;
    let mut hover_preview_candidate: Option<usize> = None;
    let mut flyout_watch_armed = false;
    let mut preview_watch_armed = false;
    let mut shell_rescan_armed = false;
    let mut drag_state: Option<DragState> = None;
    let context_menu_open = false;

    let (mon_rect, _) = primary_monitor_and_work_area();
    autohide.update_policy(
        policy.autohide,
        y_offset,
        mon_rect,
        policy.position.as_str(),
        policy.edge_trigger_thickness,
        pill_screen_rect(win_x, win_y, rest_pill),
    );

    schedule_clock_timer(hwnd, style.needs_1s_clock_timer());
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }

    render_frame(
        hwnd,
        &cfg,
        &mut gfx,
        &mut res,
        &style,
        &mut items,
        &layout_items,
        &scanner,
        drag_state.as_ref(),
        &mut animator,
        &mut effect_mgr,
        &mut battery_cache,
        active_flyout.is_some() || active_preview.is_some(),
        win_w as f64,
        win_h as f64,
        false,
        expanded_bounds,
        &mut last_region,
        log,
    )?;
    input.dirty = false;

    if autohide.enabled {
        autohide.tuck();
    }

    let mut animating = false;
    let mut busy = false;
    let mut last_tick = Instant::now();
    let mut last_widget_lift = false;

    loop {
        if busy {
            let mut msg = Default::default();
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    spotlight.dismiss();
                    launchpad.dismiss();
                    wallpaper.dismiss();
                    side_panels.dismiss_all();
                    desktop_widgets.dismiss_all();
                    desktop_groups.dismiss_all();
                    widget_runtime.alerts.close_all();
                    drop(media_capsule);
                    drop(active_flyout.take());
                    drop(active_preview.take());
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        } else {
            let mut msg = Default::default();
            let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if ret.0 <= 0 {
                spotlight.dismiss();
                launchpad.dismiss();
                wallpaper.dismiss();
                side_panels.dismiss_all();
                desktop_widgets.dismiss_all();
                desktop_groups.dismiss_all();
                widget_runtime.alerts.close_all();
                drop(media_capsule);
                drop(active_flyout.take());
                drop(active_preview.take());
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return Ok(());
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    spotlight.dismiss();
                    launchpad.dismiss();
                    wallpaper.dismiss();
                    side_panels.dismiss_all();
                    desktop_widgets.dismiss_all();
                    desktop_groups.dismiss_all();
                    widget_runtime.alerts.close_all();
                    drop(media_capsule);
                    drop(active_flyout.take());
                    drop(active_preview.take());
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                    return Ok(());
                }
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            last_tick = Instant::now();
        }

        if input.edge_triggered {
            input.edge_triggered = false;
            autohide.reveal();
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some() || active_preview.is_some(),
                context_menu_open,
            );
            input.dirty = true;
        }

        if input.reveal_dock {
            input.reveal_dock = false;
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                input.reload_config = true;
            }
            autohide.reveal();
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some() || active_preview.is_some(),
                context_menu_open,
            );
            input.dirty = true;
        }

        if input.open_settings {
            input.open_settings = false;
            if let Err(e) =
                settings_server::open_settings_ui(cfg.path(), notify_hwnd, None, None, None)
            {
                log(&format!(
                    "[Settings] Error abriendo configuración por mensaje: {e}"
                ));
            }
        }

        if input.mouse_entered {
            input.mouse_entered = false;
            autohide.on_dock_mouse_enter();
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                input.reload_config = true;
            } else if refresh_running_state(
                &policy,
                &style,
                &gfx,
                &mut scanner,
                own_pid,
                &mut items,
                &mut disp_to_pinned,
                &mut layout_items,
                &mut animator,
                &mut expanded_bounds,
                &mut rest_pill,
                &mut last_region,
                win_w,
                win_h,
                log,
            ) {
                input.dirty = true;
            }
        }

        if input.mouse_left {
            input.mouse_left = false;
            cancel_timer_candidate(hwnd, TIMER_GROUP_HOVER_ID, &mut hover_group_candidate);
            cancel_timer_candidate(hwnd, TIMER_PREVIEW_HOVER_ID, &mut hover_preview_candidate);
            autohide.on_dock_mouse_leave(
                active_flyout.is_some() || active_preview.is_some(),
                context_menu_open,
                effect_mgr.is_active(),
            );
        }

        if input.capture_lost {
            input.capture_lost = false;
            if drag_state.take().is_some() {
                input.dirty = true;
            }
            input.lbtn_down_at = None;
            input.lbtn_is_down = false;
        }

        // Arrastrar/soltar archivos externos (WM_DROPFILES)
        if !input.pending_dropped_files.is_empty() {
            let dropped = std::mem::take(&mut input.pending_dropped_files);
            if !policy.locked
                && handle_dropped_files(
                    hwnd,
                    &dropped,
                    &items,
                    &disp_to_pinned,
                    &animator.last_rects,
                    policy.position.is_vertical(),
                    cfg.path(),
                    log,
                )
            {
                input.reload_config = true;
            }
        }

        // Drag-and-drop interno
        if let (Some((lx, ly)), true) = (input.lbtn_down_at, input.lbtn_is_down) {
            if !policy.locked && drag_state.is_none() {
                if let (Some(cx), Some(cy)) = (input.cursor_local_x, input.cursor_local_y) {
                    let dist = ((cx - lx).powi(2) + (cy - ly).powi(2)).sqrt();
                    if dist > 8.0 {
                        if let Some(d_idx) = hit_test_item(&animator.last_rects, lx, ly) {
                            if let Some(p_idx) = disp_to_pinned.get(d_idx).copied().flatten() {
                                if !items[d_idx].is_dynamic {
                                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                                    close_preview(
                                        hwnd,
                                        &mut active_preview,
                                        &mut preview_watch_armed,
                                    );
                                    cancel_timer_candidate(
                                        hwnd,
                                        TIMER_GROUP_HOVER_ID,
                                        &mut hover_group_candidate,
                                    );
                                    cancel_timer_candidate(
                                        hwnd,
                                        TIMER_PREVIEW_HOVER_ID,
                                        &mut hover_preview_candidate,
                                    );
                                    unsafe {
                                        let _ = SetCapture(hwnd);
                                    }
                                    drag_state = Some(DragState {
                                        src_disp_idx: d_idx,
                                        src_pinned_idx: p_idx,
                                        is_app: items[d_idx].layout.kind == ItemKind::App,
                                        cursor_x: cx,
                                        cursor_y: cy,
                                        target: None,
                                    });
                                    input.dirty = true;
                                }
                            }
                        }
                    }
                }
            } else if let Some(ds) = drag_state.as_mut() {
                if let (Some(cx), Some(cy)) = (input.cursor_local_x, input.cursor_local_y) {
                    ds.cursor_x = cx;
                    ds.cursor_y = cy;
                    ds.target = compute_drag_target(
                        ds.src_disp_idx,
                        ds.is_app,
                        cx,
                        cy,
                        &items,
                        &animator.last_rects,
                        policy.position.is_vertical(),
                    );
                    input.dirty = true;
                }
                let esc = (unsafe { GetAsyncKeyState(0x1B) } as u16 & 0x8000) != 0;
                if esc {
                    drag_state = None;
                    input.lbtn_down_at = None;
                    input.lbtn_is_down = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    input.dirty = true;
                }
            }
        }

        if input.reload_config {
            input.reload_config = false;
            // Coalesce ráfagas de recarga (p. ej. arrastrar sliders desde Configuración)
            let mut drain_msg = Default::default();
            while unsafe {
                PeekMessageW(
                    &mut drain_msg,
                    Some(hwnd),
                    WM_APP_RELOAD_CONFIG,
                    WM_APP_RELOAD_CONFIG,
                    PM_REMOVE,
                )
            }
            .as_bool()
            {}
            last_cfg_mtime = file_mtime(cfg.path());
            close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
            close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
            if let Err(e) = reload_config_in_place(
                hwnd,
                &mut cfg,
                y_offset,
                &mut policy,
                &mut style,
                &mut win_x,
                &mut win_y,
                &mut win_w,
                &mut win_h,
                &mut gfx,
                &mut res,
                &mut scanner,
                own_pid,
                &mut items,
                &mut disp_to_pinned,
                &mut layout_items,
                &mut animator,
                &mut expanded_bounds,
                &mut rest_pill,
                &mut last_region,
                &mut autohide,
                &mut last_items_sig,
                log,
            ) {
                log(&format!("[Config] Error en recarga en vivo: {e}"));
            } else {
                schedule_clock_timer(
                    hwnd,
                    style.needs_1s_clock_timer() || widget_runtime.alerts.has_active_schedules(),
                );
                wallpaper.sync(&gfx, &cfg, y_offset, log);
                side_panels.sync(
                    &gfx,
                    &cfg,
                    hwnd,
                    cfg.path(),
                    &mut widget_runtime,
                    y_offset,
                    log,
                );
                let hosted_widgets = side_panels.hosted_widget_ids();
                desktop_widgets.sync(
                    &gfx,
                    &cfg,
                    hwnd,
                    cfg.path(),
                    &hosted_widgets,
                    &mut widget_runtime,
                    y_offset,
                    log,
                );
                desktop_groups.sync(
                    &gfx,
                    &cfg,
                    hwnd,
                    cfg.path(),
                    &mut widget_runtime,
                    y_offset,
                    log,
                );
                media_capsule.sync(
                    &gfx,
                    &cfg,
                    hwnd,
                    pill_screen_rect(win_x, win_y, rest_pill),
                    policy.position,
                    y_offset,
                    log,
                );
                input.dirty = true;
            }
        }

        if input.display_changed {
            input.display_changed = false;
            wallpaper.on_display_change(&gfx, &cfg, y_offset, log);
            side_panels.sync(
                &gfx,
                &cfg,
                hwnd,
                cfg.path(),
                &mut widget_runtime,
                y_offset,
                log,
            );
        }
        if let Some((side, tab_idx)) = input.side_panel_trigger.take() {
            side_panels.open_side(
                side,
                tab_idx,
                &gfx,
                &cfg,
                hwnd,
                cfg.path(),
                &mut widget_runtime,
                y_offset,
                log,
            );
        }
        if let Some(side) = input.side_panel_close.take() {
            side_panels.close_side(side);
        }
        if let Some(side) = input.side_panel_test.take() {
            side_panels.toggle_side(
                side,
                &gfx,
                &cfg,
                hwnd,
                cfg.path(),
                &mut widget_runtime,
                y_offset,
                log,
            );
        }

        if let Some(side) = input.side_panel_preview.take() {
            side_panels.preview_zone(&gfx, &cfg, side, y_offset, log);
        }
        if let Some(gidx) = input.group_popup_open.take() {
            desktop_groups.open_popup_by_index(
                gidx,
                &gfx,
                hwnd,
                &mut widget_runtime,
                y_offset,
                log,
            );
        }
        if input.group_popup_close {
            input.group_popup_close = false;
            desktop_groups.close_popup();
        }

        if input.close_spotlight {
            input.close_spotlight = false;
            spotlight.dismiss();
        }
        if input.poll_spotlight_icons {
            input.poll_spotlight_icons = false;
            spotlight.poll_icons(&gfx, log);
        }
        if input.close_launchpad {
            input.close_launchpad = false;
            launchpad.dismiss();
        }
        if input.poll_launchpad_icons {
            input.poll_launchpad_icons = false;
            launchpad.poll_icons(&gfx, log);
        }
        if input.media_update {
            input.media_update = false;
            media_capsule.on_worker_update(
                &gfx,
                pill_screen_rect(win_x, win_y, rest_pill),
                policy.position,
                y_offset,
                log,
            );
        }
        if input.toggle_spotlight {
            input.toggle_spotlight = false;
            close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
            close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
            launchpad.dismiss();
            spotlight.toggle(&gfx, &cfg, hwnd, cfg.path().to_path_buf(), y_offset, log);
        }
        if input.toggle_launchpad {
            input.toggle_launchpad = false;
            close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
            close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
            spotlight.dismiss();
            let lmode = if cfg
                .get_str("general", "launcher_mode", "windows")
                .trim()
                .eq_ignore_ascii_case("fullscreen")
            {
                LaunchpadMode::Fullscreen
            } else {
                LaunchpadMode::Drawer
            };
            launchpad.toggle(
                &gfx,
                &cfg,
                hwnd,
                cfg.path().to_path_buf(),
                lmode,
                y_offset,
                log,
            );
        }

        if input.preview_effect {
            input.preview_effect = false;
            let cur_mtime = file_mtime(cfg.path());
            if cur_mtime != last_cfg_mtime {
                last_cfg_mtime = cur_mtime;
                let _ = reload_config_in_place(
                    hwnd,
                    &mut cfg,
                    y_offset,
                    &mut policy,
                    &mut style,
                    &mut win_x,
                    &mut win_y,
                    &mut win_w,
                    &mut win_h,
                    &mut gfx,
                    &mut res,
                    &mut scanner,
                    own_pid,
                    &mut items,
                    &mut disp_to_pinned,
                    &mut layout_items,
                    &mut animator,
                    &mut expanded_bounds,
                    &mut rest_pill,
                    &mut last_region,
                    &mut autohide,
                    &mut last_items_sig,
                    log,
                );
            }
            autohide.reveal();
            autohide.last_leave_at = Instant::now() + Duration::from_millis(1600);
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some() || active_preview.is_some(),
                context_menu_open,
            );

            let candidates: Vec<&str> = items
                .iter()
                .filter(|it| {
                    matches!(
                        it.layout.kind,
                        ItemKind::App | ItemKind::Group | ItemKind::Action
                    ) && !it.id.is_empty()
                })
                .map(|it| it.id.as_str())
                .collect();
            if !candidates.is_empty() {
                let mid = candidates[candidates.len() / 2];
                effect_mgr.trigger(mid, &cfg, true);
                input.dirty = true;
            }
        }

        if let Some(sh_wparam) = input.pending_shell_hook.take() {
            autohide.handle_shell_hook(
                sh_wparam,
                input.mouse_inside,
                active_flyout.as_ref().map(|f| f.hwnd),
                context_menu_open,
                effect_mgr.is_active(),
            );
            let event_code = sh_wparam & 0x7FFF;
            if matches!(event_code, 1 | 2 | 4 | 6) && !shell_rescan_armed {
                shell_rescan_armed = true;
                unsafe {
                    let _ = SetTimer(Some(hwnd), TIMER_SHELL_RESCAN_ID, 180, None);
                }
            }
        }

        if input.shell_rescan_tick {
            input.shell_rescan_tick = false;
            shell_rescan_armed = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_SHELL_RESCAN_ID);
            }
            if refresh_running_state(
                &policy,
                &style,
                &gfx,
                &mut scanner,
                own_pid,
                &mut items,
                &mut disp_to_pinned,
                &mut layout_items,
                &mut animator,
                &mut expanded_bounds,
                &mut rest_pill,
                &mut last_region,
                win_w,
                win_h,
                log,
            ) {
                input.dirty = true;
            }
        }

        if input.show_desktop_z_tick {
            input.show_desktop_z_tick = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID);
            }
            if autohide.is_revealed || !autohide.enabled {
                set_dock_topmost(hwnd);
            } else {
                autohide.sync_tucked_zorder();
            }
            desktop_widgets.refresh_zorder(last_widget_lift, hwnd);
        }

        if input.autohide_watch_tick {
            input.autohide_watch_tick = false;
            if autohide.on_watch_tick(
                policy.autohide_delay,
                input.mouse_inside,
                active_flyout.is_some() || active_preview.is_some(),
                context_menu_open,
                effect_mgr.is_active(),
            ) {
                close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                autohide.tuck();
                input.mouse_inside = false;
                input.dirty = true;
            }
        }

        let want_widget_lift =
            policy.show_widgets_on_dock_hover && autohide.enabled && autohide.is_revealed;
        if want_widget_lift != last_widget_lift {
            last_widget_lift = want_widget_lift;
            desktop_widgets.set_dock_lift(want_widget_lift, hwnd);
        }

        if let Some((cx, cy)) = input.pending_click.take() {
            settings_server::close_settings_ui(cfg.path(), false);
            input.lbtn_is_down = false;
            input.lbtn_down_at = None;
            cancel_timer_candidate(hwnd, TIMER_GROUP_HOVER_ID, &mut hover_group_candidate);
            cancel_timer_candidate(hwnd, TIMER_PREVIEW_HOVER_ID, &mut hover_preview_candidate);

            if let Some(ds) = drag_state.take() {
                unsafe {
                    let _ = ReleaseCapture();
                }
                if let Some(target) = ds.target {
                    if commit_drag_drop(cfg.path(), ds.src_pinned_idx, target, &disp_to_pinned, log)
                    {
                        input.reload_config = true;
                    }
                }
                input.dirty = true;
            } else if let Some(idx) = hit_test_item(&animator.last_rects, cx, cy) {
                let shift_held = (unsafe { GetAsyncKeyState(0x10) } as u16 & 0x8000) != 0;
                if items[idx].layout.kind == ItemKind::Group {
                    close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                    let grp_id = items[idx].id.clone();
                    effect_mgr.trigger(&grp_id, &cfg, false);
                    let toggle_off = active_flyout
                        .as_ref()
                        .is_some_and(|fl| fl.group_id == grp_id);
                    if toggle_off {
                        close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                        autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    } else {
                        open_group_at_index(
                            hwnd,
                            &gfx,
                            &cfg,
                            policy.position.as_str(),
                            win_x,
                            win_y,
                            &items,
                            &animator.last_rects,
                            idx,
                            &mut active_flyout,
                            &mut flyout_watch_armed,
                            log,
                        );
                        autohide.disarm_watch_timer();
                    }
                    input.dirty = true;
                } else if items[idx].layout.kind == ItemKind::RunningWin {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                    if shift_held && !items[idx].target.trim().is_empty() {
                        let out = execute_item(
                            ItemKind::App,
                            &items[idx].name,
                            &items[idx].target,
                            "",
                            "",
                            false,
                            cfg.path(),
                            notify_hwnd,
                            log,
                        );
                        if out.executed {
                            effect_mgr.trigger(&items[idx].id, &cfg, false);
                        }
                    } else {
                        let wins = match_item_windows(&items[idx], &scanner.records);
                        if wins.len() > 1 {
                            open_preview_at_index(
                                hwnd,
                                &gfx,
                                policy.position.as_str(),
                                win_x,
                                win_y,
                                &items,
                                &animator.last_rects,
                                &scanner,
                                idx,
                                &mut active_preview,
                                &mut preview_watch_armed,
                            );
                        } else if let Some(w) = wins.first() {
                            activate_window(w.hwnd_raw);
                        } else {
                            activate_window(items[idx].hwnd_raw);
                        }
                    }
                    input.dirty = true;
                } else {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    let it = &items[idx];
                    let matching = if it.layout.kind == ItemKind::App && !shift_held {
                        match_item_windows(it, &scanner.records)
                    } else {
                        Vec::new()
                    };
                    if matching.len() == 1 {
                        close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                        activate_window(matching[0].hwnd_raw);
                        effect_mgr.trigger(&it.id, &cfg, false);
                        input.dirty = true;
                    } else if matching.len() > 1 {
                        open_preview_at_index(
                            hwnd,
                            &gfx,
                            policy.position.as_str(),
                            win_x,
                            win_y,
                            &items,
                            &animator.last_rects,
                            &scanner,
                            idx,
                            &mut active_preview,
                            &mut preview_watch_armed,
                        );
                        autohide.disarm_watch_timer();
                        input.dirty = true;
                    } else if it.layout.kind == ItemKind::Action
                        && it.action_type.trim().eq_ignore_ascii_case("app_launcher")
                    {
                        close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                        let lmode = cfg
                            .get_str("general", "launcher_mode", "windows")
                            .trim()
                            .to_ascii_lowercase();
                        match lmode.as_str() {
                            "fullscreen" => {
                                spotlight.dismiss();
                                launchpad.toggle(
                                    &gfx,
                                    &cfg,
                                    hwnd,
                                    cfg.path().to_path_buf(),
                                    LaunchpadMode::Fullscreen,
                                    y_offset,
                                    log,
                                );
                            }
                            "custom" => {
                                spotlight.dismiss();
                                launchpad.toggle(
                                    &gfx,
                                    &cfg,
                                    hwnd,
                                    cfg.path().to_path_buf(),
                                    LaunchpadMode::Drawer,
                                    y_offset,
                                    log,
                                );
                            }
                            _ => {
                                open_start_menu();
                            }
                        }
                        effect_mgr.trigger(&it.id, &cfg, false);
                        input.dirty = true;
                    } else {
                        close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                        let outcome = execute_item(
                            it.layout.kind,
                            &it.name,
                            &it.target,
                            &it.args,
                            &it.action_type,
                            it.run_as_admin,
                            cfg.path(),
                            notify_hwnd,
                            log,
                        );
                        if outcome.executed {
                            effect_mgr.trigger(&it.id, &cfg, false);
                            input.dirty = true;
                        }
                        if outcome.post_show_desktop {
                            unsafe {
                                let _ = SetTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID, 180, None);
                            }
                        }
                    }
                }
            }
        }

        if let Some((cx, cy)) = input.pending_context_menu.take() {
            cancel_timer_candidate(hwnd, TIMER_GROUP_HOVER_ID, &mut hover_group_candidate);
            cancel_timer_candidate(hwnd, TIMER_PREVIEW_HOVER_ID, &mut hover_preview_candidate);
            close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
            close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
            autohide.disarm_watch_timer();
            let menu_act = handle_context_menu(
                hwnd,
                &gfx,
                cx,
                cy,
                &items,
                &disp_to_pinned,
                &animator.last_rects,
                &scanner.records,
                &policy,
                &style,
                cfg.path(),
                notify_hwnd,
                log,
            );
            match menu_act {
                ContextMenuResult::None => {}
                ContextMenuResult::LaunchedItem {
                    idx,
                    post_show_desktop,
                } => {
                    if let Some(it) = items.get(idx) {
                        effect_mgr.trigger(&it.id, &cfg, false);
                        input.dirty = true;
                    }
                    if post_show_desktop {
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID, 180, None);
                        }
                    }
                }
                ContextMenuResult::OpenPreview(idx) => {
                    open_preview_at_index(
                        hwnd,
                        &gfx,
                        policy.position.as_str(),
                        win_x,
                        win_y,
                        &items,
                        &animator.last_rects,
                        &scanner,
                        idx,
                        &mut active_preview,
                        &mut preview_watch_armed,
                    );
                    autohide.disarm_watch_timer();
                    input.dirty = true;
                }
                ContextMenuResult::OpenGroup(idx) => {
                    if let Some(it) = items.get(idx) {
                        effect_mgr.trigger(&it.id, &cfg, false);
                    }
                    open_group_at_index(
                        hwnd,
                        &gfx,
                        &cfg,
                        policy.position.as_str(),
                        win_x,
                        win_y,
                        &items,
                        &animator.last_rects,
                        idx,
                        &mut active_flyout,
                        &mut flyout_watch_armed,
                        log,
                    );
                    input.dirty = true;
                }
                ContextMenuResult::ReloadConfig => {
                    input.reload_config = true;
                    input.dirty = true;
                }
                ContextMenuResult::OpenSpotlight => {
                    input.toggle_spotlight = true;
                }
                ContextMenuResult::OpenLaunchpad => {
                    input.toggle_launchpad = true;
                }
            }
            autohide.last_leave_at = Instant::now();
            autohide.sync_watch_timer(
                input.mouse_inside,
                active_flyout.is_some() || active_preview.is_some(),
                false,
            );
        }

        if input.group_hover_tick {
            input.group_hover_tick = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_GROUP_HOVER_ID);
            }
            if let Some(cand_idx) = hover_group_candidate.take() {
                if input.mouse_inside
                    && !context_menu_open
                    && drag_state.is_none()
                    && animator.hovered_index == Some(cand_idx)
                    && items
                        .get(cand_idx)
                        .is_some_and(|it| it.layout.kind == ItemKind::Group)
                {
                    let already_same = active_flyout
                        .as_ref()
                        .is_some_and(|fl| fl.group_id == items[cand_idx].id);
                    if !already_same {
                        close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                        open_group_at_index(
                            hwnd,
                            &gfx,
                            &cfg,
                            policy.position.as_str(),
                            win_x,
                            win_y,
                            &items,
                            &animator.last_rects,
                            cand_idx,
                            &mut active_flyout,
                            &mut flyout_watch_armed,
                            log,
                        );
                        autohide.disarm_watch_timer();
                        input.dirty = true;
                    }
                }
            }
        }

        if input.preview_hover_tick {
            input.preview_hover_tick = false;
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_PREVIEW_HOVER_ID);
            }
            if let Some(cand_idx) = hover_preview_candidate.take() {
                if input.mouse_inside
                    && !context_menu_open
                    && drag_state.is_none()
                    && active_flyout.is_none()
                    && animator.hovered_index == Some(cand_idx)
                {
                    if let Some(it) = items.get(cand_idx) {
                        let already_same = active_preview
                            .as_ref()
                            .is_some_and(|pv| pv.owner_item_id == it.id);
                        if !already_same
                            && matches!(it.layout.kind, ItemKind::App | ItemKind::RunningWin)
                        {
                            open_preview_at_index(
                                hwnd,
                                &gfx,
                                policy.position.as_str(),
                                win_x,
                                win_y,
                                &items,
                                &animator.last_rects,
                                &scanner,
                                cand_idx,
                                &mut active_preview,
                                &mut preview_watch_armed,
                            );
                            if active_preview.is_some() {
                                autohide.disarm_watch_timer();
                                input.dirty = true;
                            }
                        }
                    }
                }
            }
        }

        if input.flyout_watch_tick {
            input.flyout_watch_tick = false;
            let hov_dock_id = if input.mouse_inside {
                animator
                    .hovered_index
                    .and_then(|i| items.get(i))
                    .map(|it| it.id.as_str())
            } else {
                None
            };
            let dismiss = active_flyout
                .as_mut()
                .is_some_and(|fl| fl.should_dismiss(input.mouse_inside, hov_dock_id));
            if dismiss {
                close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                autohide.last_leave_at = Instant::now();
                autohide.sync_watch_timer(
                    input.mouse_inside,
                    active_preview.is_some(),
                    context_menu_open,
                );
                input.dirty = true;
            }
        }

        if input.preview_watch_tick {
            input.preview_watch_tick = false;
            let hov_item = if input.mouse_inside {
                animator.hovered_index.and_then(|i| items.get(i))
            } else {
                None
            };
            let over_owner = active_preview
                .as_ref()
                .zip(hov_item)
                .is_some_and(|(pv, it)| pv.owner_item_id == it.id);
            let over_other = active_preview
                .as_ref()
                .zip(hov_item)
                .is_some_and(|(pv, it)| pv.owner_item_id != it.id);
            let dismiss = active_preview
                .as_mut()
                .is_some_and(|pv| pv.should_dismiss(over_owner, over_other));
            if dismiss {
                close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                autohide.last_leave_at = Instant::now();
                autohide.sync_watch_timer(
                    input.mouse_inside,
                    active_flyout.is_some(),
                    context_menu_open,
                );
                input.dirty = true;
            }
        }

        if let Some(fl) = active_flyout.as_mut() {
            match fl.poll_and_render(&gfx, cfg.path(), notify_hwnd, log) {
                Ok(FlyoutEvent::None) => {}
                Ok(FlyoutEvent::CloseRequested) => {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    autohide.last_leave_at = Instant::now();
                    autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    input.dirty = true;
                }
                Ok(FlyoutEvent::ReloadConfig) => {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    input.reload_config = true;
                    input.dirty = true;
                }
                Ok(FlyoutEvent::LaunchChild {
                    group_id,
                    child,
                    as_admin,
                }) => {
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    let outcome = execute_item(
                        child.kind,
                        &child.name,
                        &child.target,
                        &child.args,
                        &child.action_type,
                        as_admin || child.run_as_admin,
                        cfg.path(),
                        notify_hwnd,
                        log,
                    );
                    if outcome.executed {
                        effect_mgr.trigger(&group_id, &cfg, false);
                    }
                    if outcome.post_show_desktop {
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_SHOW_DESKTOP_Z_ID, 180, None);
                        }
                    }
                    autohide.last_leave_at = Instant::now();
                    autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    input.dirty = true;
                }
                Err(e) => {
                    log(&format!("[Flyout] Error de renderizado: {e}"));
                    close_flyout(hwnd, &mut active_flyout, &mut flyout_watch_armed);
                    input.dirty = true;
                }
            }
        }

        if let Some(pv) = active_preview.as_mut() {
            let owner_id = pv.owner_item_id.clone();
            match pv.poll_and_render() {
                Ok(PreviewEvent::None) => {}
                Ok(PreviewEvent::Activate(target_hw)) => {
                    close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                    activate_window(target_hw);
                    autohide.last_leave_at = Instant::now();
                    autohide.sync_watch_timer(input.mouse_inside, false, context_menu_open);
                    input.dirty = true;
                }
                Ok(PreviewEvent::CloseTarget) => {
                    close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                    if !shell_rescan_armed {
                        shell_rescan_armed = true;
                        unsafe {
                            let _ = SetTimer(Some(hwnd), TIMER_SHELL_RESCAN_ID, 220, None);
                        }
                    }
                    input.dirty = true;
                }
                Ok(PreviewEvent::LaunchNew) => {
                    close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                    if let Some(it) = items.iter().find(|i| i.id == owner_id) {
                        let out = execute_item(
                            ItemKind::App,
                            &it.name,
                            &it.target,
                            &it.args,
                            "",
                            it.run_as_admin,
                            cfg.path(),
                            notify_hwnd,
                            log,
                        );
                        if out.executed {
                            effect_mgr.trigger(&it.id, &cfg, false);
                        }
                    }
                    input.dirty = true;
                }
                Err(e) => {
                    log(&format!("[Preview] Error de renderizado: {e}"));
                    close_preview(hwnd, &mut active_preview, &mut preview_watch_armed);
                    input.dirty = true;
                }
            }
        }

        if !input.time_alert_tray_clicks.is_empty() {
            widget_runtime
                .alerts
                .pending_tray_clicks
                .append(&mut input.time_alert_tray_clicks);
            let _ = widget_runtime.alerts.poll(&gfx, hwnd, cfg.path(), hwnd);
        }

        if input.clock_tick {
            input.clock_tick = false;
            let _ = widget_runtime.alerts.poll(&gfx, hwnd, cfg.path(), hwnd);
            schedule_clock_timer(
                hwnd,
                style.needs_1s_clock_timer() || widget_runtime.alerts.has_active_schedules(),
            );
            input.dirty = true;
        }

        if busy && input.mouse_inside {
            if let Some((cx, cy)) = client_cursor_pos(hwnd) {
                input.cursor_local_x = Some(cx);
                input.cursor_local_y = Some(cy);
            }
        }

        let now = Instant::now();
        let dt = now.duration_since(last_tick).as_secs_f64();
        last_tick = now;

        let prev_hov = animator.hovered_index;
        let pill_hovered = input.mouse_inside;
        let (needs_redraw, still_animating) = animator.step(
            &layout_items,
            &style.layout_cfg,
            win_w as f64,
            win_h as f64,
            dt,
            input.mouse_inside,
            input.cursor_local_x,
            input.cursor_local_y,
            pill_hovered,
        );

        if animator.hovered_index != prev_hov {
            if let Some(h_idx) = animator
                .hovered_index
                .filter(|_| input.mouse_inside && !context_menu_open && drag_state.is_none())
            {
                if let Some(it) = items.get(h_idx) {
                    if it.layout.kind == ItemKind::Group {
                        cancel_timer_candidate(
                            hwnd,
                            TIMER_PREVIEW_HOVER_ID,
                            &mut hover_preview_candidate,
                        );
                        let already_open = active_flyout
                            .as_ref()
                            .is_some_and(|fl| fl.group_id == it.id);
                        if !already_open && hover_group_candidate != Some(h_idx) {
                            hover_group_candidate = Some(h_idx);
                            unsafe {
                                let _ = SetTimer(Some(hwnd), TIMER_GROUP_HOVER_ID, 220, None);
                            }
                        }
                    } else if matches!(it.layout.kind, ItemKind::App | ItemKind::RunningWin) {
                        cancel_timer_candidate(
                            hwnd,
                            TIMER_GROUP_HOVER_ID,
                            &mut hover_group_candidate,
                        );
                        let has_wins = !match_item_windows(it, &scanner.records).is_empty();
                        if has_wins && active_flyout.is_none() {
                            let already_open = active_preview
                                .as_ref()
                                .is_some_and(|pv| pv.owner_item_id == it.id);
                            if !already_open && hover_preview_candidate != Some(h_idx) {
                                hover_preview_candidate = Some(h_idx);
                                unsafe {
                                    let _ = SetTimer(Some(hwnd), TIMER_PREVIEW_HOVER_ID, 280, None);
                                }
                            }
                        } else {
                            cancel_timer_candidate(
                                hwnd,
                                TIMER_PREVIEW_HOVER_ID,
                                &mut hover_preview_candidate,
                            );
                        }
                    } else {
                        cancel_timer_candidate(
                            hwnd,
                            TIMER_GROUP_HOVER_ID,
                            &mut hover_group_candidate,
                        );
                        cancel_timer_candidate(
                            hwnd,
                            TIMER_PREVIEW_HOVER_ID,
                            &mut hover_preview_candidate,
                        );
                    }
                }
            } else {
                cancel_timer_candidate(hwnd, TIMER_GROUP_HOVER_ID, &mut hover_group_candidate);
                cancel_timer_candidate(hwnd, TIMER_PREVIEW_HOVER_ID, &mut hover_preview_candidate);
            }
        }

        let effects_running = effect_mgr.is_active();
        let want_expanded =
            input.mouse_inside || still_animating || effects_running || drag_state.is_some();
        if needs_redraw || effects_running || input.dirty || animating != still_animating {
            input.dirty = false;
            render_frame(
                hwnd,
                &cfg,
                &mut gfx,
                &mut res,
                &style,
                &mut items,
                &layout_items,
                &scanner,
                drag_state.as_ref(),
                &mut animator,
                &mut effect_mgr,
                &mut battery_cache,
                active_flyout.is_some() || active_preview.is_some(),
                win_w as f64,
                win_h as f64,
                want_expanded,
                expanded_bounds,
                &mut last_region,
                log,
            )?;
            if effects_running && !effect_mgr.is_active() {
                input.dirty = true;
                autohide.sync_watch_timer(
                    input.mouse_inside,
                    active_flyout.is_some() || active_preview.is_some(),
                    context_menu_open,
                );
            }
        }

        let flyout_anim = active_flyout.as_ref().is_some_and(|f| f.is_animating());
        animating = still_animating;
        busy = still_animating
            || effect_mgr.is_active()
            || flyout_anim
            || drag_state.is_some()
            || input.dirty;
    }
}

fn pill_screen_rect(win_x: i32, win_y: i32, rp: RectF) -> RECT {
    RECT {
        left: win_x + rp.x1.floor() as i32,
        top: win_y + rp.y1.floor() as i32,
        right: win_x + rp.x2.ceil() as i32,
        bottom: win_y + rp.y2.ceil() as i32,
    }
}

fn cancel_timer_candidate(hwnd: HWND, timer_id: usize, candidate: &mut Option<usize>) {
    if candidate.take().is_some() {
        unsafe {
            let _ = KillTimer(Some(hwnd), timer_id);
        }
    }
}

fn close_flyout(hwnd: HWND, active_flyout: &mut Option<GroupFlyout>, watch_armed: &mut bool) {
    if active_flyout.take().is_some() && *watch_armed {
        *watch_armed = false;
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_FLYOUT_WATCH_ID);
        }
    }
}

fn close_preview(
    hwnd: HWND,
    active_preview: &mut Option<WindowPreviewFlyout>,
    watch_armed: &mut bool,
) {
    if active_preview.take().is_some() && *watch_armed {
        *watch_armed = false;
        unsafe {
            let _ = KillTimer(Some(hwnd), TIMER_PREVIEW_WATCH_ID);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn refresh_running_state(
    policy: &GeneralPolicy,
    style: &AppearanceStyle,
    gfx: &GfxContext,
    scanner: &mut RunningWindowsScanner,
    own_pid: u32,
    items: &mut Vec<DockItemEntry>,
    disp_to_pinned: &mut Vec<Option<usize>>,
    layout_items: &mut Vec<LayoutItem>,
    animator: &mut WaveAnimator,
    expanded_bounds: &mut (i32, i32, i32, i32),
    rest_pill: &mut RectF,
    last_region: &mut Option<RegionMode>,
    win_w: i32,
    win_h: i32,
    log: &mut dyn FnMut(&str),
) -> bool {
    let prev_indicators: Vec<bool> = items
        .iter()
        .map(|it| !match_item_windows(it, &scanner.records).is_empty())
        .collect();
    let prev_dyn_sig: Vec<(String, String)> = items
        .iter()
        .filter(|it| it.is_dynamic)
        .map(|it| (it.dyn_key.clone(), it.name.clone()))
        .collect();

    scanner.scan(own_pid);

    if policy.show_open_windows {
        let mut pinned_only = Vec::new();
        for (idx, it) in std::mem::take(items).into_iter().enumerate() {
            if disp_to_pinned.get(idx).copied().flatten().is_some() {
                pinned_only.push(it);
            }
        }
        let dyn_items = scanner.build_dynamic_items(
            &pinned_only,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            log,
        );
        let new_dyn_sig: Vec<(String, String)> = dyn_items
            .iter()
            .map(|it| (it.dyn_key.clone(), it.name.clone()))
            .collect();
        let (combined, map) =
            combine_pinned_and_dynamic(pinned_only, dyn_items, true, &policy.open_windows_position);
        *items = combined;
        *disp_to_pinned = map;
        if new_dyn_sig != prev_dyn_sig {
            *layout_items = items.iter().map(|it| it.layout.clone()).collect();
            if animator.current_sizes.len() != layout_items.len() {
                *animator = WaveAnimator::new(layout_items.len(), style.layout_cfg.base_icon_size);
            }
            let (eb, rp) =
                compute_expanded_region_bounds(layout_items, &style.layout_cfg, win_w, win_h);
            *expanded_bounds = eb;
            *rest_pill = rp;
            *last_region = None;
            return true;
        }
    }

    let new_indicators: Vec<bool> = items
        .iter()
        .map(|it| !match_item_windows(it, &scanner.records).is_empty())
        .collect();
    new_indicators != prev_indicators
}

#[allow(clippy::too_many_arguments)]
fn open_group_at_index(
    hwnd: HWND,
    gfx: &GfxContext,
    cfg: &Config,
    dock_pos: &str,
    win_x: i32,
    win_y: i32,
    items: &[DockItemEntry],
    rects: &[RectF],
    idx: usize,
    active_flyout: &mut Option<GroupFlyout>,
    watch_armed: &mut bool,
    log: &mut dyn FnMut(&str),
) {
    close_flyout(hwnd, active_flyout, watch_armed);
    let (Some(item), Some(r)) = (items.get(idx), rects.get(idx)) else {
        return;
    };
    let screen_rect = RECT {
        left: win_x + r.x1.round() as i32,
        top: win_y + r.y1.round() as i32,
        right: win_x + r.x2.round() as i32,
        bottom: win_y + r.y2.round() as i32,
    };
    match GroupFlyout::open(
        gfx,
        cfg,
        &item.id,
        item.children.clone(),
        screen_rect,
        dock_pos,
    ) {
        Ok(fl) => {
            *active_flyout = Some(fl);
            if !*watch_armed {
                *watch_armed = true;
                unsafe {
                    let _ = SetTimer(Some(hwnd), TIMER_FLYOUT_WATCH_ID, 45, None);
                }
            }
        }
        Err(e) => log(&format!(
            "[Flyout] Error abriendo carpeta '{}': {e}",
            item.name
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn open_preview_at_index(
    hwnd: HWND,
    gfx: &GfxContext,
    dock_pos: &str,
    win_x: i32,
    win_y: i32,
    items: &[DockItemEntry],
    rects: &[RectF],
    scanner: &RunningWindowsScanner,
    idx: usize,
    active_preview: &mut Option<WindowPreviewFlyout>,
    watch_armed: &mut bool,
) {
    close_preview(hwnd, active_preview, watch_armed);
    let (Some(item), Some(r)) = (items.get(idx), rects.get(idx)) else {
        return;
    };
    let wins = match_item_windows(item, &scanner.records);
    if wins.is_empty() {
        return;
    }
    let screen_rect = RECT {
        left: win_x + r.x1.round() as i32,
        top: win_y + r.y1.round() as i32,
        right: win_x + r.x2.round() as i32,
        bottom: win_y + r.y2.round() as i32,
    };
    let can_new = !item.target.trim().is_empty();
    if let Ok(pv) = WindowPreviewFlyout::open(
        gfx,
        &item.id,
        &item.name,
        &wins,
        can_new,
        screen_rect,
        dock_pos,
    ) {
        *active_preview = Some(pv);
        if !*watch_armed {
            *watch_armed = true;
            unsafe {
                let _ = SetTimer(Some(hwnd), TIMER_PREVIEW_WATCH_ID, 45, None);
            }
        }
    }
}

fn compute_items_reload_sig(
    cfg: &Config,
    style: &AppearanceStyle,
    policy: &GeneralPolicy,
) -> String {
    let items_json = cfg
        .raw_data()
        .get("items")
        .map(|v| v.to_string())
        .unwrap_or_default();
    format!(
        "{:.2}|{:.2}|{}|{}|{}",
        style.layout_cfg.base_icon_size,
        style.layout_cfg.max_zoom,
        policy.show_open_windows,
        policy.open_windows_position,
        items_json
    )
}

#[allow(clippy::too_many_arguments)]
fn reload_config_in_place(
    hwnd: HWND,
    cfg: &mut Config,
    y_offset: i32,
    policy: &mut GeneralPolicy,
    style: &mut AppearanceStyle,
    win_x: &mut i32,
    win_y: &mut i32,
    win_w: &mut i32,
    win_h: &mut i32,
    gfx: &mut GfxContext,
    res: &mut RenderResources,
    scanner: &mut RunningWindowsScanner,
    own_pid: u32,
    items: &mut Vec<DockItemEntry>,
    disp_to_pinned: &mut Vec<Option<usize>>,
    layout_items: &mut Vec<LayoutItem>,
    animator: &mut WaveAnimator,
    expanded_bounds: &mut (i32, i32, i32, i32),
    rest_pill: &mut RectF,
    last_region: &mut Option<RegionMode>,
    autohide: &mut AutohideController,
    last_items_sig: &mut String,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    cfg.reload()?;
    *policy = GeneralPolicy::from_config(cfg);
    *style = AppearanceStyle::from_config(cfg, policy.position);
    let (nx, ny, nw, nh) = compute_window_bounds(style, policy.position, y_offset);
    let size_changed = nw != *win_w || nh != *win_h;
    let pos_changed = nx != *win_x || ny != *win_y || size_changed;

    *win_x = nx;
    *win_y = ny;
    *win_w = nw;
    *win_h = nh;

    if pos_changed {
        unsafe {
            let _ = SetWindowPos(hwnd, None, nx, ny, nw, nh, SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    let resized_recreated = if size_changed && gfx.resize(nw as u32, nh as u32).is_err() {
        *gfx = GfxContext::new(hwnd, nw as u32, nh as u32)?;
        true
    } else {
        false
    };

    let new_items_sig = compute_items_reload_sig(cfg, style, policy);
    let need_items_reload = resized_recreated || new_items_sig != *last_items_sig;
    if need_items_reload {
        let prev_pinned: Vec<DockItemEntry> = std::mem::take(items)
            .into_iter()
            .filter(|it| !it.is_dynamic)
            .collect();
        let pinned_only = load_dock_items(
            cfg,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            log,
        );
        drop(prev_pinned);

        scanner.scan(own_pid);
        let dyn_items = if policy.show_open_windows {
            scanner.build_dynamic_items(
                &pinned_only,
                &gfx.d2d_ctx,
                style.layout_cfg.base_icon_size,
                style.layout_cfg.max_zoom,
                log,
            )
        } else {
            Vec::new()
        };
        let (combined, map) = combine_pinned_and_dynamic(
            pinned_only,
            dyn_items,
            policy.show_open_windows,
            &policy.open_windows_position,
        );
        *items = combined;
        *disp_to_pinned = map;
        *layout_items = items.iter().map(|it| it.layout.clone()).collect();
        *animator = WaveAnimator::new(layout_items.len(), style.layout_cfg.base_icon_size);
        *last_items_sig = new_items_sig;
    }

    *res = RenderResources::new(gfx, style)?;
    if animator.current_sizes.len() != layout_items.len() {
        *animator = WaveAnimator::new(layout_items.len(), style.layout_cfg.base_icon_size);
    }
    let (eb, rp) = compute_expanded_region_bounds(layout_items, &style.layout_cfg, nw, nh);
    *expanded_bounds = eb;
    *rest_pill = rp;
    *last_region = None;

    let (mon_rect, _) = primary_monitor_and_work_area();
    autohide.update_policy(
        policy.autohide,
        y_offset,
        mon_rect,
        policy.position.as_str(),
        policy.edge_trigger_thickness,
        pill_screen_rect(nx, ny, rp),
    );

    log(&format!(
        "[Config] Recarga en vivo aplicada ({} elementos, pos={}, size={nw}x{nh})",
        items.len(),
        policy.position.as_str()
    ));
    Ok(())
}

enum ContextMenuResult {
    None,
    LaunchedItem { idx: usize, post_show_desktop: bool },
    OpenGroup(usize),
    OpenPreview(usize),
    ReloadConfig,
    OpenSpotlight,
    OpenLaunchpad,
}

#[allow(clippy::too_many_arguments)]
fn handle_context_menu(
    hwnd: HWND,
    gfx: &GfxContext,
    cx: f64,
    cy: f64,
    items: &[DockItemEntry],
    disp_to_pinned: &[Option<usize>],
    rects: &[RectF],
    records: &[crate::running_windows::WindowRecord],
    policy: &GeneralPolicy,
    style: &AppearanceStyle,
    config_path: &Path,
    notify_hwnd: usize,
    log: &mut dyn FnMut(&str),
) -> ContextMenuResult {
    let hit_idx = hit_test_item(rects, cx, cy);
    let mut entries: Vec<MenuEntry> = Vec::new();
    let mut matching_hwnds: Vec<isize> = Vec::new();

    if let Some(idx) = hit_idx {
        if let Some(it) = items.get(idx) {
            let label_name = if it.name.is_empty() {
                "Elemento"
            } else {
                it.name.as_str()
            };
            let pinned_idx = disp_to_pinned.get(idx).copied().flatten();
            matching_hwnds = match_item_windows(it, records)
                .into_iter()
                .map(|w| w.hwnd_raw)
                .collect();

            let build_share_sub = |raw_target: &str| -> Option<MenuEntry> {
                let clean_t = raw_target.trim().trim_matches('"');
                if clean_t.is_empty() || clean_t.to_ascii_lowercase().starts_with("shell:") {
                    return None;
                }
                let is_web = clean_t.to_ascii_lowercase().starts_with("http://")
                    || clean_t.to_ascii_lowercase().starts_with("https://");
                let exists = Path::new(clean_t).exists();
                if !exists && !is_web {
                    return None;
                }
                let mut sh = vec![MenuEntry::action_icon(
                    CMD_SHARE_COPY_PATH,
                    if is_web {
                        "Copiar enlace"
                    } else {
                        "Copiar ruta del archivo"
                    },
                    "copy",
                )];
                sh.push(MenuEntry::action_icon(
                    CMD_SHARE_MAIL,
                    if is_web {
                        "Enviar enlace por correo..."
                    } else {
                        "Enviar por correo electrónico..."
                    },
                    "share",
                ));
                if exists {
                    sh.push(MenuEntry::separator());
                    sh.push(MenuEntry::action_icon(
                        CMD_SHARE_PROPERTIES,
                        "Propiedades de Windows...",
                        "info",
                    ));
                }
                Some(MenuEntry::submenu_icon("Compartir", "share", sh))
            };

            let build_size_sub = || -> MenuEntry {
                let pct = (it.icon_scale * 100.0).round() as i32;
                let mut size_sub = vec![
                    MenuEntry::checked(
                        CMD_ICON_NORMALIZE,
                        "Ajustar al tamaño estándar del Dock",
                        it.normalize_icon || style.standardize_icon_sizes,
                    ),
                    MenuEntry::separator(),
                    MenuEntry::action(CMD_ICON_SCALE_UP, "Aumentar tamaño (+10%)"),
                    MenuEntry::action(CMD_ICON_SCALE_DOWN, "Reducir tamaño (-10%)"),
                ];
                for (k, v) in ICON_SCALE_PRESETS.iter().enumerate() {
                    size_sub.push(MenuEntry::checked(
                        CMD_ICON_SCALE_BASE + k,
                        format!("Escala fija: {v}%"),
                        (it.icon_scale * 100.0 - f64::from(*v)).abs() < 3.0,
                    ));
                }
                size_sub.push(MenuEntry::separator());
                size_sub.push(MenuEntry::checked(
                    CMD_STD_ALL,
                    "Estandarizar TODOS los iconos del Dock",
                    style.standardize_icon_sizes,
                ));
                MenuEntry::submenu_icon(format!("Tamaño del icono ({pct}%)"), "size", size_sub)
            };

            match it.layout.kind {
                ItemKind::App | ItemKind::Group | ItemKind::Action => {
                    let subtitle = match it.layout.kind {
                        ItemKind::App => {
                            if !matching_hwnds.is_empty() {
                                "En ejecución"
                            } else {
                                "Aplicación anclada"
                            }
                        }
                        ItemKind::Group => "Carpeta",
                        _ => "Acción del sistema",
                    };
                    entries.push(MenuEntry::identity(label_name, subtitle, it.bitmap.clone()));
                    entries.push(MenuEntry::separator());

                    if !it.is_dynamic && !it.id.is_empty() && pinned_idx.is_some() {
                        let mut tiles = vec![
                            MenuTile::command(CMD_PICK_ICON, "picture", "Cambiar icono"),
                            MenuTile::command(CMD_RENAME_ITEM, "rename", "Renombrar"),
                        ];
                        if !policy.locked {
                            tiles.push(MenuTile::command(
                                CMD_REMOVE_ITEM,
                                "unpin",
                                "Quitar del Dock",
                            ));
                        }
                        entries.push(MenuEntry::tiles(tiles));
                        entries.push(build_size_sub());

                        if it.layout.kind != ItemKind::Group {
                            let mut mv_sub = vec![MenuEntry::action(
                                CMD_MOVE_NEW_FOLDER,
                                if it.layout.kind == ItemKind::App {
                                    "Crear nueva carpeta con este elemento..."
                                } else {
                                    "Crear nueva carpeta con esta acción..."
                                },
                            )];
                            let groups: Vec<&DockItemEntry> = items
                                .iter()
                                .filter(|g| {
                                    g.layout.kind == ItemKind::Group
                                        && !g.is_dynamic
                                        && !g.id.is_empty()
                                })
                                .take(40)
                                .collect();
                            if !groups.is_empty() {
                                mv_sub.push(MenuEntry::separator());
                            }
                            for (k, g) in groups.iter().enumerate() {
                                mv_sub.push(MenuEntry::action(
                                    CMD_MOVE_BASE + k,
                                    format!("Carpeta: {}", g.name),
                                ));
                            }
                            entries.push(MenuEntry::submenu_icon(
                                "Mover a carpeta",
                                "move",
                                mv_sub,
                            ));
                        }

                        let mut opts = vec![MenuEntry::action(
                            CMD_PICK_ICON_FILE,
                            "Elegir imagen desde archivo...",
                        )];
                        if it.layout.kind == ItemKind::App || !it.icon_path.is_empty() {
                            opts.push(MenuEntry::red(CMD_RESTORE_ICON, "Restaurar icono original"));
                        }
                        if it.layout.kind == ItemKind::App {
                            opts.push(MenuEntry::action(
                                CMD_RUN_ADMIN,
                                "Ejecutar como administrador",
                            ));
                        } else if it.layout.kind == ItemKind::Group {
                            opts.push(MenuEntry::action(
                                CMD_UNGROUP_FOLDER,
                                "Desagrupar elementos",
                            ));
                        }
                        opts.push(MenuEntry::action(
                            CMD_INSERT_SEPARATOR,
                            "Insertar separador aquí",
                        ));
                        entries.push(MenuEntry::submenu_icon(
                            if it.layout.kind == ItemKind::Group {
                                "Opciones de carpeta"
                            } else {
                                "Más opciones"
                            },
                            "more",
                            opts,
                        ));

                        if it.layout.kind == ItemKind::Group {
                            let act_sub: Vec<MenuEntry> = WIN_ACTIONS
                                .iter()
                                .enumerate()
                                .map(|(k, a)| match a {
                                    Some((_, lbl, _, danger)) => {
                                        if *danger {
                                            MenuEntry::danger(CMD_GROUP_ACT_BASE + k, *lbl)
                                        } else {
                                            MenuEntry::action(CMD_GROUP_ACT_BASE + k, *lbl)
                                        }
                                    }
                                    None => MenuEntry::separator(),
                                })
                                .collect();
                            entries.push(MenuEntry::submenu_icon(
                                "Añadir acción a esta carpeta",
                                "add",
                                act_sub,
                            ));
                        }
                        entries.push(MenuEntry::separator());
                    }

                    match it.layout.kind {
                        ItemKind::App => {
                            if matching_hwnds.len() == 1 {
                                entries.push(MenuEntry::action_icon(
                                    CMD_ACTIVATE_WIN,
                                    "Mostrar ventana",
                                    "show",
                                ));
                            } else if matching_hwnds.len() > 1 {
                                entries.push(MenuEntry::action_icon(
                                    CMD_CHOOSE_WIN,
                                    format!("Elegir ventana ({})", matching_hwnds.len()),
                                    "show",
                                ));
                            }
                            if !matching_hwnds.is_empty() {
                                entries.push(MenuEntry::action_icon(
                                    CMD_OPEN_ITEM,
                                    "Abrir nueva ventana",
                                    "new",
                                ));
                            } else {
                                entries.push(MenuEntry::action_icon(
                                    CMD_OPEN_ITEM,
                                    "Abrir",
                                    "open",
                                ));
                            }
                            let clean_t = it.target.trim().trim_matches('"');
                            if !clean_t.is_empty() && Path::new(clean_t).exists() {
                                entries.push(MenuEntry::action_icon(
                                    CMD_OPEN_LOCATION,
                                    "Abrir ubicación",
                                    "folder",
                                ));
                            }
                            if let Some(sh) = build_share_sub(&it.target) {
                                entries.push(sh);
                            }
                        }
                        ItemKind::Group => {
                            entries.push(MenuEntry::action_icon(
                                CMD_OPEN_ITEM,
                                "Abrir carpeta",
                                "folder",
                            ));
                        }
                        _ => {
                            entries.push(MenuEntry::action_icon(
                                CMD_OPEN_ITEM,
                                "Ejecutar acción",
                                "run",
                            ));
                        }
                    }

                    if !matching_hwnds.is_empty() {
                        let c_lbl = if matching_hwnds.len() > 1 {
                            format!("Cerrar todas las ventanas ({})", matching_hwnds.len())
                        } else {
                            "Cerrar ventana".to_string()
                        };
                        entries.push(MenuEntry::danger_icon(CMD_CLOSE_ALL_WINS, c_lbl, "close"));
                        let k_lbl = if it.layout.kind == ItemKind::Group {
                            "Finalizar tareas de la carpeta"
                        } else {
                            "Finalizar tarea"
                        };
                        entries.push(MenuEntry::danger_icon(CMD_KILL_PROC, k_lbl, "stop"));
                    }
                    entries.push(MenuEntry::separator());
                }
                ItemKind::RunningWin => {
                    entries.push(MenuEntry::identity(
                        label_name,
                        "En ejecución",
                        it.bitmap.clone(),
                    ));
                    entries.push(MenuEntry::separator());
                    let mut tiles = vec![MenuTile::command(CMD_ACTIVATE_WIN, "show", "Mostrar")];
                    if !it.target.trim().is_empty() {
                        tiles.push(MenuTile::command(CMD_PIN_DYNAMIC, "pin", "Anclar"));
                    }
                    tiles.push(MenuTile::command(CMD_CLOSE_ALL_WINS, "close", "Cerrar"));
                    entries.push(MenuEntry::tiles(tiles));
                    let clean_t = it.target.trim().trim_matches('"');
                    if !clean_t.is_empty() && Path::new(clean_t).exists() {
                        entries.push(MenuEntry::action_icon(
                            CMD_OPEN_LOCATION,
                            "Abrir ubicación",
                            "folder",
                        ));
                    }
                    if let Some(sh) = build_share_sub(&it.target) {
                        entries.push(sh);
                    }
                    entries.push(MenuEntry::submenu_icon(
                        "Posición de ventanas",
                        "position",
                        vec![
                            MenuEntry::checked(
                                CMD_OWP_BASE,
                                "A la izquierda",
                                policy.open_windows_position == "left",
                            ),
                            MenuEntry::checked(
                                CMD_OWP_BASE + 1,
                                "En medio (Centro)",
                                policy.open_windows_position == "center",
                            ),
                            MenuEntry::checked(
                                CMD_OWP_BASE + 2,
                                "A la derecha",
                                policy.open_windows_position == "right",
                            ),
                        ],
                    ));
                    entries.push(MenuEntry::danger_icon(
                        CMD_KILL_PROC,
                        "Finalizar tarea",
                        "stop",
                    ));
                    entries.push(MenuEntry::separator());
                }
                ItemKind::Battery => {
                    entries.push(MenuEntry::identity(
                        "Batería",
                        "Widget del Dock",
                        it.bitmap.clone(),
                    ));
                    entries.push(MenuEntry::separator());
                    let mut tiles =
                        vec![MenuTile::command(CMD_POWER_OPTIONS, "battery", "Energía")];
                    if !policy.locked && !it.is_dynamic && pinned_idx.is_some() {
                        tiles.push(MenuTile::command(
                            CMD_REMOVE_ITEM,
                            "unpin",
                            "Quitar del Dock",
                        ));
                    }
                    entries.push(MenuEntry::tiles(tiles));
                    let bat_sub: Vec<MenuEntry> = BATTERY_STYLES
                        .iter()
                        .enumerate()
                        .map(|(k, (id_str, lbl))| {
                            MenuEntry::checked(
                                CMD_BAT_STYLE_BASE + k,
                                *lbl,
                                style.battery_style.eq_ignore_ascii_case(id_str),
                            )
                        })
                        .collect();
                    entries.push(MenuEntry::submenu_icon(
                        "Estilo de batería",
                        "style",
                        bat_sub,
                    ));
                    if !it.is_dynamic && pinned_idx.is_some() {
                        entries.push(MenuEntry::action_icon(
                            CMD_INSERT_SEPARATOR,
                            "Insertar separador aquí",
                            "separator",
                        ));
                    }
                    entries.push(MenuEntry::separator());
                }
                ItemKind::Clock => {
                    entries.push(MenuEntry::identity(
                        "Reloj",
                        "Widget del Dock",
                        it.bitmap.clone(),
                    ));
                    entries.push(MenuEntry::separator());
                    let mut tiles = vec![MenuTile::command(
                        CMD_DATETIME_SETTINGS,
                        "clock",
                        "Fecha y hora",
                    )];
                    if !policy.locked && !it.is_dynamic && pinned_idx.is_some() {
                        tiles.push(MenuTile::command(
                            CMD_REMOVE_ITEM,
                            "unpin",
                            "Quitar del Dock",
                        ));
                    }
                    entries.push(MenuEntry::tiles(tiles));
                    let (cur_ap, cur_sc) = Config::load(config_path)
                        .map(|c| {
                            (
                                c.get_str("appearance", "dock_clock_aspect", "5_3")
                                    .to_string(),
                                c.get_f64("appearance", "dock_clock_scale", 1.0),
                            )
                        })
                        .unwrap_or_else(|_| ("5_3".to_string(), 1.0));
                    entries.push(MenuEntry::submenu_icon(
                        "Proporción del reloj",
                        "windows",
                        CLOCK_ASPECTS
                            .iter()
                            .enumerate()
                            .map(|(k, (id_str, lbl))| {
                                MenuEntry::checked(CMD_CLK_ASPECT_BASE + k, *lbl, cur_ap == *id_str)
                            })
                            .collect(),
                    ));
                    entries.push(MenuEntry::submenu_icon(
                        "Tamaño del reloj",
                        "size",
                        CLOCK_SCALES
                            .iter()
                            .enumerate()
                            .map(|(k, (v, lbl))| {
                                MenuEntry::checked(
                                    CMD_CLK_SCALE_BASE + k,
                                    *lbl,
                                    (cur_sc - *v).abs() < 0.06,
                                )
                            })
                            .collect(),
                    ));
                    let mut typo_sub: Vec<MenuEntry> = CLOCK_FONTS
                        .iter()
                        .enumerate()
                        .map(|(k, ff)| {
                            MenuEntry::checked(
                                CMD_CLK_FONT_BASE + k,
                                format!("Fuente: {ff}"),
                                style.clock_font_family.eq_ignore_ascii_case(ff),
                            )
                        })
                        .collect();
                    typo_sub.push(MenuEntry::separator());
                    for (k, (v, lbl)) in CLOCK_FONT_SCALES.iter().enumerate() {
                        typo_sub.push(MenuEntry::checked(
                            CMD_CLK_FSCALE_BASE + k,
                            *lbl,
                            (f64::from(style.clock_font_scale) - *v).abs() < 0.06,
                        ));
                    }
                    typo_sub.push(MenuEntry::separator());
                    typo_sub.push(MenuEntry::checked(
                        CMD_CLK_BOLD,
                        "Negrita",
                        style.clock_font_bold,
                    ));
                    typo_sub.push(MenuEntry::checked(
                        CMD_CLK_ITALIC,
                        "Cursiva",
                        style.clock_font_italic,
                    ));
                    entries.push(MenuEntry::submenu_icon("Tipografía", "font", typo_sub));
                    let clk_sub: Vec<MenuEntry> = CLOCK_STYLES
                        .iter()
                        .enumerate()
                        .map(|(k, (id_str, lbl))| {
                            MenuEntry::checked(
                                CMD_CLK_STYLE_BASE + k,
                                *lbl,
                                style.clock_style == *id_str,
                            )
                        })
                        .collect();
                    entries.push(MenuEntry::submenu_icon(
                        "Estilo del reloj",
                        "style",
                        clk_sub,
                    ));
                    entries.push(MenuEntry::checked(
                        CMD_CLK_24H,
                        "Formato 24 horas",
                        style.clock_24h,
                    ));
                    entries.push(MenuEntry::checked(
                        CMD_CLK_SECONDS,
                        "Mostrar segundero",
                        style.clock_seconds,
                    ));
                    entries.push(MenuEntry::checked(
                        CMD_CLK_DATE,
                        "Mostrar fecha",
                        style.clock_show_date,
                    ));
                    if !it.is_dynamic && pinned_idx.is_some() {
                        entries.push(MenuEntry::action_icon(
                            CMD_INSERT_SEPARATOR,
                            "Insertar separador aquí",
                            "separator",
                        ));
                    }
                    entries.push(MenuEntry::separator());
                }
                ItemKind::Separator => {
                    if !policy.locked && !it.is_dynamic && pinned_idx.is_some() {
                        entries.push(MenuEntry::danger_icon(
                            CMD_REMOVE_ITEM,
                            "Quitar separador",
                            "unpin",
                        ));
                        entries.push(MenuEntry::separator());
                    }
                }
            }
        }
    }

    let add_sub = {
        let mut v = vec![
            MenuEntry::action(CMD_ADD_FILE, "Añadir programa o archivo..."),
            MenuEntry::action(CMD_ADD_FOLDER, "Crear nueva carpeta..."),
            MenuEntry::action(CMD_ADD_CLOCK, "Widget: Reloj y Fecha en Dockbar"),
            MenuEntry::action(CMD_ADD_BATTERY, "Widget: Porcentaje de Batería"),
        ];
        for (k, (_, lbl, _)) in DOCK_BUTTONS.iter().enumerate() {
            v.push(MenuEntry::action(CMD_ADD_BUTTON_BASE + k, *lbl));
        }
        v.push(MenuEntry::action(
            CMD_ADD_SEPARATOR,
            "Insertar separador al final",
        ));
        v
    };
    let ow_sub = vec![
        MenuEntry::checked(
            CMD_TOGGLE_OPEN_WINDOWS,
            "Mostrar abiertas en Dockbar",
            policy.show_open_windows,
        ),
        MenuEntry::separator(),
        MenuEntry::checked(
            CMD_OWP_BASE,
            "Posición: Izquierda",
            policy.open_windows_position == "left",
        ),
        MenuEntry::checked(
            CMD_OWP_BASE + 1,
            "Posición: En medio (Centro)",
            policy.open_windows_position == "center",
        ),
        MenuEntry::checked(
            CMD_OWP_BASE + 2,
            "Posición: Derecha",
            policy.open_windows_position == "right",
        ),
    ];
    let win_sub = {
        let mut v = vec![
            MenuEntry::action(
                CMD_ADD_POWER_FOLDER,
                "Carpeta: Energía (Apagar, Reiniciar, Bloquear...)",
            ),
            MenuEntry::separator(),
        ];
        for (k, a) in WIN_ACTIONS.iter().enumerate() {
            match a {
                Some((_, lbl, _, danger)) => {
                    if *danger {
                        v.push(MenuEntry::danger(CMD_WINACT_BASE + k, *lbl));
                    } else {
                        v.push(MenuEntry::action(CMD_WINACT_BASE + k, *lbl));
                    }
                }
                None => v.push(MenuEntry::separator()),
            }
        }
        v
    };
    let pos_sub = vec![
        MenuEntry::checked(
            CMD_POS_BOTTOM,
            "Abajo",
            policy.position == DockPosition::Bottom,
        ),
        MenuEntry::checked(CMD_POS_TOP, "Arriba", policy.position == DockPosition::Top),
        MenuEntry::checked(
            CMD_POS_LEFT,
            "Izquierda",
            policy.position == DockPosition::Left,
        ),
        MenuEntry::checked(
            CMD_POS_RIGHT,
            "Derecha",
            policy.position == DockPosition::Right,
        ),
    ];
    let icons_sub = vec![
        MenuEntry::checked(CMD_STD_ALL, "Tamaño uniforme", style.standardize_icon_sizes),
        MenuEntry::checked(CMD_TOGGLE_LOCKED, "Bloquear iconos", policy.locked),
        MenuEntry::separator(),
        MenuEntry::submenu_icon("Ubicación en Pantalla", "position", pos_sub),
    ];

    entries.push(MenuEntry::header("Dockbar"));
    entries.push(MenuEntry::submenu_icon("Añadir al Dock", "add", add_sub));
    entries.push(MenuEntry::submenu_icon(
        "Apps y carpetas abiertas",
        "apps",
        ow_sub,
    ));
    entries.push(MenuEntry::submenu_icon(
        "Acciones de Windows",
        "windows",
        win_sub,
    ));
    entries.push(MenuEntry::submenu_icon(
        "Iconos del Dock",
        "icons",
        icons_sub,
    ));
    entries.push(MenuEntry::action_icon(
        CMD_OPEN_SETTINGS,
        "Configuración",
        "settings",
    ));
    entries.push(MenuEntry::separator());
    entries.push(MenuEntry::danger_icon(
        CMD_EXIT,
        "Salir de Alioth Dockbar",
        "exit",
    ));

    let mut pt = POINT {
        x: cx.round() as i32,
        y: cy.round() as i32,
    };
    unsafe {
        let _ = ClientToScreen(hwnd, &mut pt);
    }

    let cmd = show_dock_menu(gfx, hwnd, pt, &entries, style.menu_theme).unwrap_or(0);
    let pinned_hit = hit_idx.and_then(|d| disp_to_pinned.get(d).copied().flatten());
    let hit_item = hit_idx.and_then(|i| items.get(i));

    match cmd {
        CMD_CHOOSE_WIN => {
            if let Some(idx) = hit_idx {
                return ContextMenuResult::OpenPreview(idx);
            }
        }
        CMD_KILL_PROC => {
            let mut targets = matching_hwnds.clone();
            if let Some(it) = hit_item {
                if it.hwnd_raw != 0 {
                    targets.push(it.hwnd_raw);
                }
            }
            terminate_window_processes(&targets, std::process::id(), log);
        }
        CMD_ACTIVATE_WIN => {
            if let Some(&hw) = matching_hwnds.first() {
                activate_window(hw);
            } else if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                activate_window(it.hwnd_raw);
            }
        }
        CMD_CLOSE_ALL_WINS => {
            for hw in matching_hwnds {
                let hwnd_t = HWND(hw as *mut c_void);
                unsafe {
                    let _ = PostMessageW(Some(hwnd_t), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                if it.hwnd_raw != 0 {
                    let hwnd_t = HWND(it.hwnd_raw as *mut c_void);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd_t), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
        CMD_PIN_DYNAMIC => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                let cache_dir = app_dir().join("cache").join("icons");
                let icon_path = icon_extract::extract_icon_to_png(&it.target, "", &cache_dir, 128)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let new_it = json!({
                    "id": new_item_id("app"),
                    "type": "app",
                    "name": it.name,
                    "target": it.target,
                    "args": "",
                    "icon_path": icon_path,
                    "run_as_admin": false
                });
                if mutate_config_push_item(config_path, new_it).is_ok() {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_OPEN_ITEM => {
            if let Some(idx) = hit_idx {
                if let Some(it) = items.get(idx) {
                    if it.layout.kind == ItemKind::Group {
                        return ContextMenuResult::OpenGroup(idx);
                    }
                    let out = execute_item(
                        it.layout.kind,
                        &it.name,
                        &it.target,
                        &it.args,
                        &it.action_type,
                        it.run_as_admin,
                        config_path,
                        notify_hwnd,
                        log,
                    );
                    if out.executed {
                        return ContextMenuResult::LaunchedItem {
                            idx,
                            post_show_desktop: out.post_show_desktop,
                        };
                    }
                }
            }
        }
        CMD_RUN_ADMIN => {
            if let Some(idx) = hit_idx {
                if let Some(it) = items.get(idx) {
                    if shell_exec("runas", &it.target, &it.args, &it.name, log) {
                        return ContextMenuResult::LaunchedItem {
                            idx,
                            post_show_desktop: false,
                        };
                    }
                }
            }
        }
        CMD_OPEN_LOCATION => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                open_file_location(&it.target, log);
            }
        }
        CMD_UNGROUP_FOLDER => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                if ungroup_in_config(config_path, &it.id).is_ok() {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_REMOVE_ITEM => {
            if let Some(p_idx) = hit_idx.and_then(|d| disp_to_pinned.get(d).copied().flatten()) {
                let res = Config::mutate_file(config_path, |root| {
                    if let Some(arr) = root.get_mut("items").and_then(|v| v.as_array_mut()) {
                        if p_idx < arr.len() {
                            arr.remove(p_idx);
                        }
                    }
                    Ok(())
                });
                if res.is_ok() {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_PICK_ICON => {
            if let Some(it) = hit_idx.and_then(|i| items.get(i)) {
                if let Err(e) = settings_server::open_settings_ui(
                    config_path,
                    notify_hwnd,
                    Some(&it.id),
                    None,
                    None,
                ) {
                    log(&format!("[Settings] Error abriendo selector de icono: {e}"));
                }
            }
        }
        CMD_ADD_SEPARATOR => {
            if mutate_config_push_item(
                config_path,
                json!({"id": new_item_id("sep"), "type": "separator"}),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_ADD_CLOCK => {
            if mutate_config_push_item(
                config_path,
                json!({"id": new_item_id("clk"), "type": "clock", "name": "Reloj"}),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_ADD_BATTERY => {
            if mutate_config_push_item(
                config_path,
                json!({"id": new_item_id("bat"), "type": "battery", "name": "Batería"}),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_POS_BOTTOM | CMD_POS_TOP | CMD_POS_LEFT | CMD_POS_RIGHT => {
            let p_str = match cmd {
                CMD_POS_TOP => "top",
                CMD_POS_LEFT => "left",
                CMD_POS_RIGHT => "right",
                _ => "bottom",
            };
            if mutate_setting(config_path, "general", "position", json!(p_str)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_TOGGLE_LOCKED => {
            if mutate_setting(config_path, "general", "locked", json!(!policy.locked)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_TOGGLE_OPEN_WINDOWS => {
            if mutate_setting(
                config_path,
                "general",
                "show_open_windows",
                json!(!policy.show_open_windows),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_CLK_24H => {
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_24h",
                json!(!style.clock_24h),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_CLK_SECONDS => {
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_seconds",
                json!(!style.clock_seconds),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_CLK_DATE => {
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_show_date",
                json!(!style.clock_show_date),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_CLK_STYLE_BASE..CMD_CLK_STYLE_BASE + CLOCK_STYLES.len()).contains(&c) => {
            let st_id = CLOCK_STYLES[c - CMD_CLK_STYLE_BASE].0;
            if mutate_setting(config_path, "appearance", "dock_clock_style", json!(st_id)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_BAT_STYLE_BASE..CMD_BAT_STYLE_BASE + BATTERY_STYLES.len()).contains(&c) => {
            let st_id = BATTERY_STYLES[c - CMD_BAT_STYLE_BASE].0;
            if mutate_setting(
                config_path,
                "appearance",
                "dock_battery_style",
                json!(st_id),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_PICK_ICON_FILE | CMD_RESTORE_ICON => {
            if let Some(p) = pinned_hit {
                let icon = if cmd == CMD_RESTORE_ICON {
                    Some(String::new())
                } else {
                    settings_server::pick_icon_file_import()
                };
                if let Some(icon) = icon {
                    let ok = mutate_pinned(config_path, p, |o| {
                        o.insert("icon_path".to_string(), json!(icon));
                    })
                    .is_ok();
                    if ok {
                        return ContextMenuResult::ReloadConfig;
                    }
                }
            }
        }
        CMD_ICON_NORMALIZE => {
            if let (Some(p), Some(it)) = (pinned_hit, hit_item) {
                let nv = !it.normalize_icon;
                if mutate_pinned(config_path, p, |o| {
                    o.insert("normalize_icon".to_string(), json!(nv));
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_ICON_SCALE_UP | CMD_ICON_SCALE_DOWN => {
            if let (Some(p), Some(it)) = (pinned_hit, hit_item) {
                let delta = if cmd == CMD_ICON_SCALE_UP { 0.10 } else { -0.10 };
                let ns = ((it.icon_scale + delta).clamp(0.65, 1.35) * 100.0).round() / 100.0;
                if mutate_pinned(config_path, p, |o| {
                    o.insert("icon_scale".to_string(), json!(ns));
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        c if (CMD_ICON_SCALE_BASE..CMD_ICON_SCALE_BASE + ICON_SCALE_PRESETS.len()).contains(&c) => {
            if let Some(p) = pinned_hit {
                let ns = f64::from(ICON_SCALE_PRESETS[c - CMD_ICON_SCALE_BASE]) / 100.0;
                if mutate_pinned(config_path, p, |o| {
                    o.insert("icon_scale".to_string(), json!(ns));
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_STD_ALL => {
            if mutate_setting(
                config_path,
                "appearance",
                "standardize_icon_sizes",
                json!(!style.standardize_icon_sizes),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_RENAME_ITEM => {
            if let (Some(p), Some(it)) = (pinned_hit, hit_item) {
                if let Some(new_name) = prompt_text_modal(
                    gfx,
                    hwnd,
                    "Cambiar Nombre",
                    "Introduce la nueva etiqueta para este icono:",
                    &it.name,
                    style.menu_theme,
                ) {
                    if mutate_pinned(config_path, p, |o| {
                        o.insert("name".to_string(), json!(new_name));
                    })
                    .is_ok()
                    {
                        return ContextMenuResult::ReloadConfig;
                    }
                }
            }
        }
        CMD_SHARE_MAIL => {
            if let Some(it) = hit_item {
                let subj = url_encode_simple(&it.name);
                let body = url_encode_simple(it.target.trim().trim_matches('"'));
                let uri = format!("mailto:?subject={subj}&body={body}");
                shell_exec("open", &uri, "", "Correo", log);
            }
        }
        CMD_CLK_BOLD => {
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_font_bold",
                json!(!style.clock_font_bold),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_CLK_ITALIC => {
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_font_italic",
                json!(!style.clock_font_italic),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_CLK_FONT_BASE..CMD_CLK_FONT_BASE + CLOCK_FONTS.len()).contains(&c) => {
            let ff = CLOCK_FONTS[c - CMD_CLK_FONT_BASE];
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_font_family",
                json!(ff),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_CLK_FSCALE_BASE..CMD_CLK_FSCALE_BASE + CLOCK_FONT_SCALES.len()).contains(&c) => {
            let sc = CLOCK_FONT_SCALES[c - CMD_CLK_FSCALE_BASE].0;
            if mutate_setting(
                config_path,
                "appearance",
                "dock_clock_font_scale",
                json!(sc),
            )
            .is_ok()
            {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_INSERT_SEPARATOR => {
            if let Some(p) = pinned_hit {
                let sep = json!({"id": new_item_id("sep"), "type": "separator"});
                if mutate_items(config_path, |arr| {
                    arr.insert(p.min(arr.len()), sep);
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_MOVE_NEW_FOLDER => {
            if let Some(p) = pinned_hit {
                let gid = new_item_id("grp");
                if mutate_items(config_path, |arr| {
                    if p < arr.len() {
                        let orig = arr[p].clone();
                        arr[p] = json!({
                            "id": gid,
                            "type": "group",
                            "name": "Nueva Carpeta",
                            "items": [orig]
                        });
                    }
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        c if (CMD_MOVE_BASE..CMD_MOVE_BASE + 40).contains(&c) => {
            let target_id = items
                .iter()
                .filter(|g| g.layout.kind == ItemKind::Group && !g.is_dynamic && !g.id.is_empty())
                .nth(c - CMD_MOVE_BASE)
                .map(|g| g.id.clone());
            if let (Some(p), Some(tid)) = (pinned_hit, target_id) {
                if mutate_items(config_path, |arr| {
                    if p >= arr.len() {
                        return;
                    }
                    let moved = arr.remove(p);
                    if let Some(g) = arr
                        .iter_mut()
                        .find(|v| v.get("id").and_then(|x| x.as_str()) == Some(tid.as_str()))
                        .and_then(|v| v.as_object_mut())
                    {
                        let key = if g.contains_key("children") && !g.contains_key("items") {
                            "children"
                        } else {
                            "items"
                        };
                        let ch = g
                            .entry(key.to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Some(a) = ch.as_array_mut() {
                            a.push(moved);
                        }
                    } else {
                        arr.insert(p.min(arr.len()), moved);
                    }
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_POWER_OPTIONS => {
            shell_exec("open", "powercfg.cpl", "", "Energía", log);
        }
        CMD_DATETIME_SETTINGS => {
            shell_exec("open", "ms-settings:dateandtime", "", "Fecha y hora", log);
        }
        CMD_SHARE_COPY_PATH => {
            if let Some(it) = hit_item {
                copy_text_to_clipboard(it.target.trim().trim_matches('"'));
            }
        }
        CMD_SHARE_PROPERTIES => {
            if let Some(it) = hit_item {
                shell_exec(
                    "properties",
                    it.target.trim().trim_matches('"'),
                    "",
                    "Propiedades",
                    log,
                );
            }
        }
        CMD_ADD_FILE => {
            if let Some(path) = settings_server::open_file_dialog(
                "Seleccionar Programa o Archivo",
                "Programas y archivos (*.exe;*.lnk;*.bat;*.cmd)\0*.exe;*.lnk;*.bat;*.cmd\0Todos los archivos (*.*)\0*.*\0\0",
            ) {
                let name = Path::new(&path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Aplicación")
                    .to_string();
                let cache_dir = app_dir().join("cache").join("icons");
                let icon = icon_extract::extract_icon_to_png(&path, "", &cache_dir, 128)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let it = json!({
                    "id": new_item_id("app"),
                    "type": "app",
                    "name": name,
                    "target": path,
                    "args": "",
                    "icon_path": icon,
                    "run_as_admin": false
                });
                if mutate_config_push_item(config_path, it).is_ok() {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_ADD_FOLDER => {
            if let Some(name) = prompt_text_modal(
                gfx,
                hwnd,
                "Nueva Carpeta",
                "Nombre de la nueva carpeta:",
                "Nueva Carpeta",
                style.menu_theme,
            ) {
                let it = json!({
                    "id": new_item_id("grp"),
                    "type": "group",
                    "name": name,
                    "items": []
                });
                if mutate_config_push_item(config_path, it).is_ok() {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        CMD_ADD_POWER_FOLDER => {
            let kids: Vec<Value> = [
                ("lock_pc", "Bloquear"),
                ("logoff_pc", "Cerrar sesión"),
                ("restart_pc", "Reiniciar"),
                ("shutdown_pc", "Apagar"),
            ]
            .iter()
            .map(|(t, n)| action_json(t, n))
            .collect();
            let it = json!({
                "id": new_item_id("grp"),
                "type": "group",
                "name": "Energía",
                "items": kids
            });
            if mutate_config_push_item(config_path, it).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_ADD_BUTTON_BASE..CMD_ADD_BUTTON_BASE + DOCK_BUTTONS.len()).contains(&c) => {
            let (t, _, n) = DOCK_BUTTONS[c - CMD_ADD_BUTTON_BASE];
            if mutate_config_push_item(config_path, action_json(t, n)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_WINACT_BASE..CMD_WINACT_BASE + WIN_ACTIONS.len()).contains(&c) => {
            if let Some((t, _, n, _)) = WIN_ACTIONS[c - CMD_WINACT_BASE] {
                if mutate_config_push_item(config_path, action_json(t, n)).is_ok() {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        c if (CMD_GROUP_ACT_BASE..CMD_GROUP_ACT_BASE + WIN_ACTIONS.len()).contains(&c) => {
            if let (Some(p), Some((t, _, n, _))) = (pinned_hit, WIN_ACTIONS[c - CMD_GROUP_ACT_BASE]) {
                let act = action_json(t, n);
                if mutate_pinned(config_path, p, |o| {
                    let key = if o.contains_key("children") && !o.contains_key("items") {
                        "children"
                    } else {
                        "items"
                    };
                    let ch = o
                        .entry(key.to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Some(a) = ch.as_array_mut() {
                        a.push(act);
                    }
                })
                .is_ok()
                {
                    return ContextMenuResult::ReloadConfig;
                }
            }
        }
        c if (CMD_OWP_BASE..CMD_OWP_BASE + OWP_VALUES.len()).contains(&c) => {
            let v = OWP_VALUES[c - CMD_OWP_BASE];
            if mutate_setting(config_path, "general", "open_windows_position", json!(v)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_CLK_ASPECT_BASE..CMD_CLK_ASPECT_BASE + CLOCK_ASPECTS.len()).contains(&c) => {
            let v = CLOCK_ASPECTS[c - CMD_CLK_ASPECT_BASE].0;
            if mutate_setting(config_path, "appearance", "dock_clock_aspect", json!(v)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        c if (CMD_CLK_SCALE_BASE..CMD_CLK_SCALE_BASE + CLOCK_SCALES.len()).contains(&c) => {
            let v = CLOCK_SCALES[c - CMD_CLK_SCALE_BASE].0;
            if mutate_setting(config_path, "appearance", "dock_clock_scale", json!(v)).is_ok() {
                return ContextMenuResult::ReloadConfig;
            }
        }
        CMD_OPEN_SPOTLIGHT => return ContextMenuResult::OpenSpotlight,
        CMD_OPEN_LAUNCHPAD => return ContextMenuResult::OpenLaunchpad,
        CMD_OPEN_SETTINGS => {
            if let Err(e) =
                settings_server::open_settings_ui(config_path, notify_hwnd, None, None, None)
            {
                log(&format!("[Settings] Error abriendo configuración: {e}"));
            }
        }
        CMD_EXIT => unsafe {
            PostQuitMessage(0);
        },
        _ => {}
    }

    ContextMenuResult::None
}

fn url_encode_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn terminate_window_processes(hwnds: &[isize], own_pid: u32, log: &mut dyn FnMut(&str)) {
    use std::collections::HashSet;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    let mut seen = HashSet::new();
    for &hw in hwnds {
        if hw == 0 {
            continue;
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(HWND(hw as *mut c_void), Some(&mut pid));
        }
        if pid == 0 || pid == own_pid || !seen.insert(pid) {
            continue;
        }
        unsafe {
            if let Ok(proc_h) = OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            ) {
                let mut buf = [0u16; 520];
                let mut len = buf.len() as u32;
                let mut is_explorer = false;
                if QueryFullProcessImageNameW(
                    proc_h,
                    PROCESS_NAME_WIN32,
                    windows::core::PWSTR(buf.as_mut_ptr()),
                    &mut len,
                )
                .is_ok()
                {
                    let exe = String::from_utf16_lossy(&buf[..len as usize]).to_ascii_lowercase();
                    is_explorer = exe.ends_with("\\explorer.exe") || exe == "explorer.exe";
                }
                if !is_explorer {
                    let _ = TerminateProcess(proc_h, 1);
                    log(&format!("[Proc] Proceso terminado pid={pid}"));
                }
                let _ = CloseHandle(proc_h);
            }
        }
    }
}

fn action_json(action_type: &str, name: &str) -> Value {
    json!({
        "id": new_item_id("act"),
        "type": "action",
        "name": name,
        "action_type": action_type
    })
}

fn mutate_items(path: &Path, f: impl FnOnce(&mut Vec<Value>)) -> Result<(), String> {
    Config::mutate_file(path, |root| {
        let arr = root
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "items inválido".to_string())?;
        f(arr);
        Ok(())
    })
    .map(|_| ())
}

fn mutate_pinned(
    path: &Path,
    idx: usize,
    f: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> Result<(), String> {
    Config::mutate_file(path, |root| {
        let obj = root
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
            .and_then(|a| a.get_mut(idx))
            .and_then(|v| v.as_object_mut())
            .ok_or_else(|| "Ítem inválido".to_string())?;
        f(obj);
        Ok(())
    })
    .map(|_| ())
}

/// Copia texto al portapapeles vía `clip.exe` (UTF-16 con BOM) sin hooks ni APIs de portapapeles directas.
fn copy_text_to_clipboard(text: &str) {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    let Ok(mut child) = Command::new("clip.exe")
        .stdin(Stdio::piped())
        .creation_flags(0x0800_0000)
        .spawn()
    else {
        return;
    };
    if let Some(mut stdin) = child.stdin.take() {
        let mut bytes = vec![0xFF, 0xFE];
        for u in text.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        let _ = stdin.write_all(&bytes);
    }
    let _ = child.wait();
}

fn new_item_id(prefix: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    format!("{prefix}_{:x}", nanos & 0xFFFF_FFFF_FFFF)
}

fn mutate_setting(path: &Path, sec: &str, key: &str, val: Value) -> Result<(), String> {
    Config::mutate_file(path, |root| {
        let obj = root
            .as_object_mut()
            .ok_or_else(|| "Config inválida".to_string())?;
        let sec_obj = obj
            .entry(sec.to_string())
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(m) = sec_obj.as_object_mut() {
            m.insert(key.to_string(), val);
        }
        Ok(())
    })
    .map(|_| ())
}

fn mutate_config_push_item(path: &Path, item: Value) -> Result<(), String> {
    Config::mutate_file(path, |root| {
        let obj = root
            .as_object_mut()
            .ok_or_else(|| "Config inválida".to_string())?;
        let arr = obj
            .entry("items".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let Some(v) = arr.as_array_mut() {
            v.push(item);
        }
        Ok(())
    })
    .map(|_| ())
}

fn compute_drag_target(
    src_disp_idx: usize,
    src_is_app: bool,
    cx: f64,
    cy: f64,
    items: &[DockItemEntry],
    rects: &[RectF],
    vertical: bool,
) -> Option<DropTarget> {
    if rects.is_empty() {
        return None;
    }
    let cur_main = if vertical { cy } else { cx };
    for (i, r) in rects.iter().enumerate() {
        if i == src_disp_idx || items.get(i).is_some_and(|it| it.is_dynamic) {
            continue;
        }
        let (a, b) = if vertical { (r.y1, r.y2) } else { (r.x1, r.x2) };
        let span = (b - a).max(1.0);
        if cur_main >= a && cur_main <= b {
            let frac = (cur_main - a) / span;
            if src_is_app
                && (0.25..=0.75).contains(&frac)
                && items
                    .get(i)
                    .is_some_and(|it| matches!(it.layout.kind, ItemKind::App | ItemKind::Group))
            {
                return Some(DropTarget::MergeInto(i));
            }
            return Some(DropTarget::Reorder(if frac < 0.5 { i } else { i + 1 }));
        }
    }

    let first_r = rects.first()?;
    let first_mid = if vertical {
        first_r.center_y()
    } else {
        first_r.center_x()
    };
    if cur_main < first_mid {
        return Some(DropTarget::Reorder(0));
    }
    Some(DropTarget::Reorder(rects.len()))
}

fn commit_drag_drop(
    config_path: &Path,
    src_pinned: usize,
    target: DropTarget,
    disp_to_pinned: &[Option<usize>],
    log: &mut dyn FnMut(&str),
) -> bool {
    let res = Config::mutate_file(config_path, |root| {
        let arr = root
            .get_mut("items")
            .and_then(|v| v.as_array_mut())
            .ok_or_else(|| "items inválido".to_string())?;
        if src_pinned >= arr.len() {
            return Err("Índice origen fuera de rango".to_string());
        }
        match target {
            DropTarget::Reorder(disp_ins) => {
                let dst_pinned = if disp_ins >= disp_to_pinned.len() {
                    arr.len()
                } else {
                    disp_to_pinned[disp_ins..]
                        .iter()
                        .flatten()
                        .copied()
                        .next()
                        .unwrap_or(arr.len())
                };
                if dst_pinned == src_pinned || dst_pinned == src_pinned + 1 {
                    return Ok(());
                }
                let moved = arr.remove(src_pinned);
                let final_dst = if dst_pinned > src_pinned {
                    (dst_pinned - 1).min(arr.len())
                } else {
                    dst_pinned.min(arr.len())
                };
                arr.insert(final_dst, moved);
            }
            DropTarget::MergeInto(disp_tgt) => {
                let Some(tgt_pinned) = disp_to_pinned.get(disp_tgt).copied().flatten() else {
                    return Ok(());
                };
                if tgt_pinned >= arr.len() || tgt_pinned == src_pinned {
                    return Ok(());
                }
                let src_val = arr[src_pinned].clone();
                let tgt_is_group = arr[tgt_pinned]
                    .get("type")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("group"));
                if tgt_is_group {
                    if let Some(obj) = arr[tgt_pinned].as_object_mut() {
                        let ch = obj
                            .entry("items".to_string())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        if let Some(ch_arr) = ch.as_array_mut() {
                            ch_arr.push(src_val);
                        }
                    }
                    arr.remove(src_pinned);
                } else {
                    let tgt_val = arr[tgt_pinned].clone();
                    let grp = json!({
                        "id": new_item_id("grp"),
                        "type": "group",
                        "name": "Nueva Carpeta",
                        "items": [tgt_val, src_val],
                    });
                    arr[tgt_pinned] = grp;
                    arr.remove(src_pinned);
                }
            }
        }
        Ok(())
    });
    if let Err(e) = res {
        log(&format!("[Drag] Error actualizando orden/carpeta: {e}"));
        false
    } else {
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_dropped_files(
    hwnd: HWND,
    dropped: &[(String, POINT)],
    items: &[DockItemEntry],
    disp_to_pinned: &[Option<usize>],
    rects: &[RectF],
    vertical: bool,
    config_path: &Path,
    log: &mut dyn FnMut(&str),
) -> bool {
    let cache_dir = app_dir().join("cache").join("icons");
    let mut changed = false;
    for (file_path, drop_pt) in dropped {
        let mut local = *drop_pt;
        unsafe {
            let _ = ScreenToClient(hwnd, &mut local);
        }
        let lx = f64::from(local.x);
        let ly = f64::from(local.y);
        let name = Path::new(file_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Acceso")
            .to_string();
        let icon_path = icon_extract::extract_icon_to_png(file_path, "", &cache_dir, 128)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let new_entry = json!({
            "id": new_item_id("app"),
            "type": "app",
            "name": name,
            "target": file_path,
            "args": "",
            "icon_path": icon_path,
            "run_as_admin": false
        });

        let hit_group_pinned = hit_test_item(rects, lx, ly).and_then(|d_idx| {
            if items
                .get(d_idx)
                .is_some_and(|it| it.layout.kind == ItemKind::Group)
            {
                disp_to_pinned.get(d_idx).copied().flatten()
            } else {
                None
            }
        });

        let res = Config::mutate_file(config_path, |root| {
            let obj = root
                .as_object_mut()
                .ok_or_else(|| "Config inválida".to_string())?;
            let arr = obj
                .entry("items".to_string())
                .or_insert_with(|| Value::Array(Vec::new()))
                .as_array_mut()
                .ok_or_else(|| "items inválido".to_string())?;
            if let Some(g_idx) = hit_group_pinned {
                if let Some(g_obj) = arr.get_mut(g_idx).and_then(|v| v.as_object_mut()) {
                    let ch = g_obj
                        .entry("items".to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if let Some(ch_arr) = ch.as_array_mut() {
                        ch_arr.push(new_entry);
                        return Ok(());
                    }
                }
            }
            let cur_main = if vertical { ly } else { lx };
            let insert_at = rects
                .iter()
                .enumerate()
                .find(|(idx, r)| {
                    disp_to_pinned.get(*idx).copied().flatten().is_some()
                        && cur_main < if vertical { r.center_y() } else { r.center_x() }
                })
                .and_then(|(idx, _)| disp_to_pinned.get(idx).copied().flatten())
                .unwrap_or(arr.len());
            arr.insert(insert_at.min(arr.len()), new_entry);
            Ok(())
        });
        if res.is_ok() {
            changed = true;
            log(&format!("[Drop] Agregado elemento al Dock: {file_path}"));
        }
    }
    changed
}

fn compute_expanded_region_bounds(
    layout_items: &[LayoutItem],
    cfg: &LayoutConfig,
    win_w: i32,
    win_h: i32,
) -> ((i32, i32, i32, i32), RectF) {
    let mut anim_rest = WaveAnimator::new(layout_items.len(), cfg.base_icon_size);
    let rest_frame = anim_rest.compute_frame(layout_items, cfg, f64::from(win_w), f64::from(win_h));

    let mut anim_exp = WaveAnimator::new(layout_items.len(), cfg.base_icon_size);
    anim_exp.pill_hover_blend = 1.0;
    let f = anim_exp.compute_frame(layout_items, cfg, f64::from(win_w), f64::from(win_h));
    if cfg.position.is_vertical() {
        let y1 = (f.pill.y1.floor() as i32 - 120).max(0);
        let y2 = (f.pill.y2.ceil() as i32 + 120).min(win_h);
        ((0, y1, win_w, y2), rest_frame.pill)
    } else {
        let x1 = (f.pill.x1.floor() as i32 - 140).max(0);
        let x2 = (f.pill.x2.ceil() as i32 + 140).min(win_w);
        ((x1, 0, x2, win_h), rest_frame.pill)
    }
}

struct PendingOverlay {
    pose: ItemEffectPose,
    icx: f64,
    icy: f64,
    item_y: f64,
    size: f64,
    floor_y: f64,
}

#[allow(clippy::too_many_arguments)]
fn render_frame(
    hwnd: HWND,
    cfg: &Config,
    gfx: &mut GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    items: &mut [DockItemEntry],
    layout_items: &[LayoutItem],
    scanner: &RunningWindowsScanner,
    drag_state: Option<&DragState>,
    animator: &mut WaveAnimator,
    effect_mgr: &mut EffectManager,
    battery_cache: &mut BatteryCache,
    flyout_open: bool,
    win_w: f64,
    win_h: f64,
    want_expanded: bool,
    expanded_bounds: (i32, i32, i32, i32),
    last_region: &mut Option<RegionMode>,
    log: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let frame = animator.compute_frame(layout_items, &style.layout_cfg, win_w, win_h);
    let now_eff = Instant::now();
    let pos = style.layout_cfg.position;
    let vertical = pos.is_vertical();
    let is_top = pos == DockPosition::Top;
    let floor_y = match pos {
        DockPosition::Top => frame.pill.y1 + 5.0,
        DockPosition::Bottom => frame.pill.y2 - 5.0,
        DockPosition::Left | DockPosition::Right => frame.pill.y2 - 5.0,
    };

    let main_span = if vertical { win_h } else { win_w };
    let fit_scale = compute_fit_scale(layout_items, &style.layout_cfg, main_span);
    let eff_base = style.layout_cfg.base_icon_size * fit_scale;

    gfx.begin_draw();

    draw_dock_pill(gfx, res, style, &frame.pill, eff_base);

    let mut overlays: Vec<PendingOverlay> = Vec::new();
    let mut clock_style_spec = ClockStyleSpec {
        style_name: &style.clock_style,
        clock_24h: style.clock_24h,
        show_seconds: style.clock_seconds,
        show_date: style.clock_show_date,
        color_rgb: style.clock_color_rgb,
        font_family: &style.clock_font_family,
        font_scale: style.clock_font_scale,
        font_bold: style.clock_font_bold,
        font_italic: style.clock_font_italic,
    };
    let _ = &mut clock_style_spec;

    for (i, item) in items.iter().enumerate() {
        let base_r = frame.item_rects[i];
        if item.layout.kind == ItemKind::Separator {
            draw_dock_separator(gfx, res, style, &frame.pill, base_r, vertical);
            continue;
        }

        let is_drag_src = drag_state.is_some_and(|ds| ds.src_disp_idx == i);
        let merge_target = drag_state
            .and_then(|ds| ds.target)
            .is_some_and(|t| t == DropTarget::MergeInto(i));

        if merge_target {
            let aura = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: base_r.x1 as f32 - 5.0,
                    top: base_r.y1 as f32 - 5.0,
                    right: base_r.x2 as f32 + 5.0,
                    bottom: base_r.y2 as f32 + 5.0,
                },
                radiusX: 16.0,
                radiusY: 16.0,
            };
            set_rgba(&res.fx_brush, 56, 189, 248, 70);
            unsafe {
                gfx.d2d_ctx.FillRoundedRectangle(&aura, &res.fx_brush);
            }
            set_rgba(&res.fx_brush, 56, 189, 248, 225);
            unsafe {
                gfx.d2d_ctx
                    .DrawRoundedRectangle(&aura, &res.fx_brush, 2.2, None);
            }
        }

        let pose_opt = effect_mgr.eval_item(&item.id, now_eff, style.effect_duration, eff_base);
        let (bounce_dy, eff_scale) = pose_opt
            .map(|p| (p.bounce_dy, p.eff_scale))
            .unwrap_or((0.0, 1.0));

        let raw_h = base_r.height();
        let raw_w = base_r.width();
        let item_y = if vertical {
            base_r.y1
        } else if is_top {
            (base_r.y1 - bounce_dy).min((win_h - raw_h - 2.0).max(0.0))
        } else {
            (base_r.y1 + bounce_dy).max(2.0)
        };
        let icx = base_r.center_x();
        let icy = item_y + raw_h * 0.5;
        let item_floor = if vertical {
            icy + raw_h * 0.45
        } else {
            floor_y
        };

        if let Some(pose) = pose_opt {
            draw_under_icon(
                &gfx.d2d_ctx,
                &res.fx_brush,
                &res.round_stroke,
                pose,
                icx,
                icy,
                raw_h,
                eff_base,
                item_floor,
                style.effect_base_rgb,
                style.effect_hi_rgb,
            );
            if matches!(
                pose.kind,
                LaunchEffectKind::GotaEnergia
                    | LaunchEffectKind::GotaRebote
                    | LaunchEffectKind::PopElastico
            ) {
                overlays.push(PendingOverlay {
                    pose,
                    icx,
                    icy,
                    item_y,
                    size: raw_h,
                    floor_y: item_floor,
                });
            }
        }

        let scaled_w = raw_w * eff_scale;
        let scaled_h = raw_h * eff_scale;
        let adj_rect = RectF {
            x1: icx - scaled_w * 0.5,
            y1: icy - scaled_h * 0.5,
            x2: icx + scaled_w * 0.5,
            y2: icy + scaled_h * 0.5,
        };

        let norm_mult = if style.standardize_icon_sizes || item.normalize_icon {
            f64::from(item.trim_scale)
        } else {
            1.0
        };
        let eff_draw_scale = (item.icon_scale * norm_mult).clamp(0.5, 1.45);
        let item_alpha = if is_drag_src { 0.35 } else { 1.0 };

        match item.layout.kind {
            ItemKind::Clock => {
                draw_dock_clock(
                    gfx,
                    &res.fx_brush,
                    &res.round_stroke,
                    &mut res.clock_formats,
                    &clock_style_spec,
                    adj_rect,
                );
            }
            ItemKind::Battery => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(
                        &gfx.d2d_ctx,
                        bmp,
                        adj_rect,
                        eff_draw_scale,
                        pos,
                        item_alpha,
                    );
                } else {
                    let bat_info = battery_cache.get();
                    let font_px = (adj_rect.height() as f32
                        * if bat_info.percent >= 100 { 0.22 } else { 0.25 })
                    .round()
                    .clamp(10.0, 44.0) as u32;
                    let fmt = res.get_placeholder_format(gfx, font_px);
                    let dst = D2D_RECT_F {
                        left: adj_rect.x1 as f32,
                        top: adj_rect.y1 as f32,
                        right: adj_rect.x2 as f32,
                        bottom: adj_rect.y2 as f32,
                    };
                    draw_battery_icon(
                        &gfx.d2d_ctx,
                        &res.fx_brush,
                        &res.round_stroke,
                        fmt.as_ref(),
                        dst,
                        bat_info,
                        &style.battery_style,
                    );
                }
            }
            ItemKind::Group => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(
                        &gfx.d2d_ctx,
                        bmp,
                        adj_rect,
                        eff_draw_scale,
                        pos,
                        item_alpha,
                    );
                } else {
                    let dst = D2D_RECT_F {
                        left: adj_rect.x1 as f32,
                        top: adj_rect.y1 as f32,
                        right: adj_rect.x2 as f32,
                        bottom: adj_rect.y2 as f32,
                    };
                    crate::icons::draw_group_fallback_icon(
                        &gfx.d2d_ctx,
                        &res.fx_brush,
                        &res.round_stroke,
                        dst,
                        &item.children,
                        cfg,
                    );
                }
            }
            ItemKind::Action => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(
                        &gfx.d2d_ctx,
                        bmp,
                        adj_rect,
                        eff_draw_scale,
                        pos,
                        item_alpha,
                    );
                } else {
                    let dst = D2D_RECT_F {
                        left: adj_rect.x1 as f32,
                        top: adj_rect.y1 as f32,
                        right: adj_rect.x2 as f32,
                        bottom: adj_rect.y2 as f32,
                    };
                    draw_action_vector_icon(
                        &gfx.d2d_ctx,
                        &res.fx_brush,
                        &res.round_stroke,
                        dst,
                        &item.action_type,
                    );
                }
            }
            _ => {
                if let Some(bmp) = item.bitmap.as_ref() {
                    draw_scaled_bitmap(
                        &gfx.d2d_ctx,
                        bmp,
                        adj_rect,
                        eff_draw_scale,
                        pos,
                        item_alpha,
                    );
                } else {
                    draw_placeholder_item(gfx, res, item, adj_rect);
                }
            }
        }

        // Indicador de app en ejecución (en los 4 bordes y 5 estilos)
        if style.show_running_indicators
            && !matches!(item.layout.kind, ItemKind::Clock | ItemKind::Battery)
            && !match_item_windows(item, &scanner.records).is_empty()
        {
            let ind_center = match pos {
                DockPosition::Top => (icx as f32, (frame.pill.y1 + 5.0) as f32),
                DockPosition::Left => ((frame.pill.x1 + 5.0) as f32, icy as f32),
                DockPosition::Right => ((frame.pill.x2 - 5.0) as f32, icy as f32),
                DockPosition::Bottom => (icx as f32, (frame.pill.y2 - 5.0) as f32),
            };
            draw_running_indicator(
                &gfx.d2d_ctx,
                &res.fx_brush,
                &style.indicator_style,
                &style.indicator_color,
                style.indicator_size,
                ind_center,
                vertical,
                raw_h as f32,
            );
        }
    }

    for ov in overlays {
        draw_over_icon(
            &gfx.d2d_ctx,
            &res.fx_brush,
            &res.round_stroke,
            ov.pose,
            ov.icx,
            ov.icy,
            ov.item_y,
            ov.size,
            ov.floor_y,
            style.effect_base_rgb,
            style.effect_hi_rgb,
        );
    }

    // Barra de inserción + fantasma durante drag-and-drop interno
    if let Some(ds) = drag_state {
        if let Some(DropTarget::Reorder(ins_idx)) = ds.target {
            let line_pos = if ins_idx == 0 {
                frame
                    .item_rects
                    .first()
                    .map(|r| if vertical { r.y1 - 4.0 } else { r.x1 - 4.0 })
                    .unwrap_or(0.0)
            } else if ins_idx >= frame.item_rects.len() {
                frame
                    .item_rects
                    .last()
                    .map(|r| if vertical { r.y2 + 4.0 } else { r.x2 + 4.0 })
                    .unwrap_or(0.0)
            } else {
                let r_prev = frame.item_rects[ins_idx - 1];
                let r_next = frame.item_rects[ins_idx];
                if vertical {
                    0.5 * (r_prev.y2 + r_next.y1)
                } else {
                    0.5 * (r_prev.x2 + r_next.x1)
                }
            };
            set_rgba(&res.fx_brush, 96, 165, 250, 240);
            unsafe {
                if vertical {
                    gfx.d2d_ctx.DrawLine(
                        Vector2 {
                            x: frame.pill.x1 as f32 + 8.0,
                            y: line_pos as f32,
                        },
                        Vector2 {
                            x: frame.pill.x2 as f32 - 8.0,
                            y: line_pos as f32,
                        },
                        &res.fx_brush,
                        3.5,
                        Some(&res.round_stroke),
                    );
                } else {
                    gfx.d2d_ctx.DrawLine(
                        Vector2 {
                            x: line_pos as f32,
                            y: frame.pill.y1 as f32 + 8.0,
                        },
                        Vector2 {
                            x: line_pos as f32,
                            y: frame.pill.y2 as f32 - 8.0,
                        },
                        &res.fx_brush,
                        3.5,
                        Some(&res.round_stroke),
                    );
                }
            }
        }
        if let Some(src_it) = items.get(ds.src_disp_idx) {
            if let Some(bmp) = src_it.bitmap.as_ref() {
                let g_sz = (eff_base * 0.92).max(28.0) as f32;
                let gx = ds.cursor_x as f32 - g_sz * 0.5;
                let gy = ds.cursor_y as f32 - g_sz * 0.5;
                let gr = D2D_RECT_F {
                    left: gx,
                    top: gy,
                    right: gx + g_sz,
                    bottom: gy + g_sz,
                };
                unsafe {
                    gfx.d2d_ctx.DrawBitmap(
                        bmp,
                        Some(&gr),
                        0.82,
                        D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                        None,
                        None,
                    );
                }
            }
        }
    }

    if style.show_labels && !flyout_open && drag_state.is_none() {
        if let Some(idx) = animator.hovered_index {
            if let Some(item) = items.get(idx) {
                if item.layout.kind != ItemKind::Separator && !effect_mgr.has_item(&item.id) {
                    let label_text = resolve_hover_label(item, style.clock_24h, battery_cache);
                    if !label_text.is_empty() {
                        draw_hover_label(
                            gfx,
                            res,
                            style,
                            &label_text,
                            frame.item_rects[idx],
                            &frame.pill,
                            win_w,
                            win_h,
                        );
                    }
                }
            }
        }
    }

    let presented_ok = gfx.end_draw_and_present()?;
    if !presented_ok {
        log("[Gfx] Dispositivo perdido/recreando recursos Direct2D/DirectComposition...");
        *gfx = GfxContext::new(hwnd, win_w as u32, win_h as u32)?;
        *res = RenderResources::new(gfx, style)?;
        reload_bitmaps(
            items,
            &gfx.d2d_ctx,
            style.layout_cfg.base_icon_size,
            style.layout_cfg.max_zoom,
            log,
        );
    }

    update_window_region_mode(
        hwnd,
        &frame.pill,
        style.layout_cfg.corner_radius,
        want_expanded,
        expanded_bounds,
        last_region,
    );

    Ok(())
}

fn draw_dock_pill(
    gfx: &GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    pill: &RectF,
    _eff_base: f64,
) {
    let ctx = &gfx.d2d_ctx;
    let pos = style.layout_cfg.position;
    let pill_w = pill.width() as f32;
    let pill_h = pill.height() as f32;
    let pill_r = (style.layout_cfg.corner_radius as f32)
        .min(pill_h * 0.5)
        .min(pill_w * 0.5);

    let bg_tilt = style.layout_cfg.bg_tilt as f32;
    if bg_tilt > 0.5 && !pos.is_vertical() {
        let tilt_inset = ((pill_h * 0.72).min(pill_w * 0.16) * (bg_tilt / 40.0)).round();
        let (top_ins, bot_ins) = if pos == DockPosition::Top {
            (0.0, tilt_inset)
        } else {
            (tilt_inset, 0.0)
        };
        if let Ok(geom) = gfx.create_rounded_trapezoid_geometry(
            pill.x1 as f32,
            pill.y1 as f32,
            pill.x2 as f32,
            pill.y2 as f32,
            top_ins,
            bot_ins,
            pill_r,
        ) {
            unsafe {
                ctx.FillGeometry(&geom, &res.pill_bg, None);
            }
            // Sutil borde de profundidad en la arista frontal del trapecio 3D
            let rim_a = ((style.bg_opacity * 0.24 * 255.0).round() as u8).clamp(14, 90);
            let rim_y = if pos == DockPosition::Top {
                pill.y1 as f32 + 2.0
            } else {
                pill.y2 as f32 - 2.0
            };
            set_rgba(&res.fx_brush, 255, 255, 255, rim_a);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: pill.x1 as f32 + pill_r * 0.5,
                        y: rim_y,
                    },
                    Vector2 {
                        x: pill.x2 as f32 - pill_r * 0.5,
                        y: rim_y,
                    },
                    &res.fx_brush,
                    2.0,
                    None,
                );
            }
            if style.border_enabled && style.border_color.a > 0.01 {
                let bw = style.border_width;
                let (br, bg, bb) = style.border_rgb;
                match style.border_style.as_str() {
                    "neon" => {
                        set_rgba(
                            &res.fx_brush,
                            br,
                            bg,
                            bb,
                            ((style.border_color.a * 0.35 * 255.0) as u8).max(15),
                        );
                        unsafe {
                            ctx.DrawGeometry(&geom, &res.fx_brush, bw * 3.0, None);
                            ctx.DrawGeometry(&geom, &res.pill_border, bw, None);
                        }
                    }
                    "double" => {
                        let w1 = (bw * 0.55).max(1.0);
                        unsafe {
                            ctx.DrawGeometry(&geom, &res.pill_border, w1, None);
                        }
                        let ins = bw + 3.0;
                        if let Ok(inner_geom) = gfx.create_rounded_trapezoid_geometry(
                            pill.x1 as f32 + ins,
                            pill.y1 as f32 + ins,
                            pill.x2 as f32 - ins,
                            pill.y2 as f32 - ins,
                            top_ins,
                            bot_ins,
                            (pill_r - ins).max(2.0),
                        ) {
                            unsafe {
                                ctx.DrawGeometry(&inner_geom, &res.pill_border, w1, None);
                            }
                        }
                    }
                    "dashed" | "dotted" => unsafe {
                        ctx.DrawGeometry(
                            &geom,
                            &res.pill_border,
                            bw,
                            res.border_dash_stroke.as_ref(),
                        );
                    },
                    _ => unsafe {
                        ctx.DrawGeometry(&geom, &res.pill_border, bw, None);
                    },
                }
            }
            return;
        }
    }

    let pill_d2d_rect = if style.round_all_corners || style.edge_offset > 0 {
        D2D_RECT_F {
            left: pill.x1 as f32,
            top: pill.y1 as f32,
            right: pill.x2 as f32,
            bottom: pill.y2 as f32,
        }
    } else {
        match pos {
            DockPosition::Top => D2D_RECT_F {
                left: pill.x1 as f32,
                top: pill.y1 as f32 - pill_r,
                right: pill.x2 as f32,
                bottom: pill.y2 as f32,
            },
            DockPosition::Left => D2D_RECT_F {
                left: pill.x1 as f32 - pill_r,
                top: pill.y1 as f32,
                right: pill.x2 as f32,
                bottom: pill.y2 as f32,
            },
            DockPosition::Right => D2D_RECT_F {
                left: pill.x1 as f32,
                top: pill.y1 as f32,
                right: pill.x2 as f32 + pill_r,
                bottom: pill.y2 as f32,
            },
            DockPosition::Bottom => D2D_RECT_F {
                left: pill.x1 as f32,
                top: pill.y1 as f32,
                right: pill.x2 as f32,
                bottom: pill.y2 as f32 + pill_r,
            },
        }
    };
    let pill_rr = D2D1_ROUNDED_RECT {
        rect: pill_d2d_rect,
        radiusX: pill_r,
        radiusY: pill_r,
    };

    unsafe {
        ctx.FillRoundedRectangle(&pill_rr, &res.pill_bg);
    }

    if style.border_enabled && style.border_color.a > 0.01 {
        let bw = style.border_width;
        let inset = bw * 0.5;
        let b_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: pill_d2d_rect.left + inset,
                top: pill_d2d_rect.top + inset,
                right: pill_d2d_rect.right - inset,
                bottom: pill_d2d_rect.bottom - inset,
            },
            radiusX: (pill_r - inset).max(1.0),
            radiusY: (pill_r - inset).max(1.0),
        };
        let (br, bg, bb) = style.border_rgb;
        match style.border_style.as_str() {
            "neon" => {
                set_rgba(
                    &res.fx_brush,
                    br,
                    bg,
                    bb,
                    ((style.border_color.a * 0.35 * 255.0) as u8).max(15),
                );
                unsafe {
                    ctx.DrawRoundedRectangle(&b_rr, &res.fx_brush, bw * 3.0, None);
                    ctx.DrawRoundedRectangle(&b_rr, &res.pill_border, bw, None);
                }
            }
            "double" => {
                let w1 = (bw * 0.55).max(1.0);
                unsafe {
                    ctx.DrawRoundedRectangle(&b_rr, &res.pill_border, w1, None);
                }
                let ins2 = bw + 3.0;
                let in_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: b_rr.rect.left + ins2,
                        top: b_rr.rect.top + ins2,
                        right: b_rr.rect.right - ins2,
                        bottom: b_rr.rect.bottom - ins2,
                    },
                    radiusX: (b_rr.radiusX - ins2).max(1.0),
                    radiusY: (b_rr.radiusY - ins2).max(1.0),
                };
                if in_rr.rect.right > in_rr.rect.left + 12.0
                    && in_rr.rect.bottom > in_rr.rect.top + 12.0
                {
                    unsafe {
                        ctx.DrawRoundedRectangle(&in_rr, &res.pill_border, w1, None);
                    }
                }
            }
            "dashed" | "dotted" => unsafe {
                ctx.DrawRoundedRectangle(
                    &b_rr,
                    &res.pill_border,
                    bw,
                    res.border_dash_stroke.as_ref(),
                );
            },
            _ => unsafe {
                ctx.DrawRoundedRectangle(&b_rr, &res.pill_border, bw, None);
            },
        }
    }
}

fn draw_dock_separator(
    gfx: &GfxContext,
    res: &RenderResources,
    style: &AppearanceStyle,
    pill: &RectF,
    base_r: RectF,
    vertical: bool,
) {
    let ctx = &gfx.d2d_ctx;
    let sw = style.separator_width;
    let (sr, sg, sb) = style.separator_rgb;
    let (p1, p2, off_vec) = if vertical {
        let cy = base_r.center_y() as f32;
        let sep_len = (pill.width() * 0.58) as f32;
        let x1 = pill.x1 as f32 + (pill.width() as f32 - sep_len) * 0.5;
        let x2 = x1 + sep_len;
        (
            Vector2 { x: x1, y: cy },
            Vector2 { x: x2, y: cy },
            Vector2 {
                x: 0.0,
                y: sw.max(2.0),
            },
        )
    } else {
        let cx = base_r.center_x() as f32;
        let sep_len = (pill.height() * 0.58) as f32;
        let y1 = pill.y1 as f32 + (pill.height() as f32 - sep_len) * 0.5;
        let y2 = y1 + sep_len;
        (
            Vector2 { x: cx, y: y1 },
            Vector2 { x: cx, y: y2 },
            Vector2 {
                x: sw.max(2.0),
                y: 0.0,
            },
        )
    };

    match style.separator_style.as_str() {
        "double" => {
            let w1 = (sw * 0.55).max(1.0);
            unsafe {
                ctx.DrawLine(
                    Vector2 {
                        x: p1.x - off_vec.x,
                        y: p1.y - off_vec.y,
                    },
                    Vector2 {
                        x: p2.x - off_vec.x,
                        y: p2.y - off_vec.y,
                    },
                    &res.separator,
                    w1,
                    None,
                );
                ctx.DrawLine(
                    Vector2 {
                        x: p1.x + off_vec.x,
                        y: p1.y + off_vec.y,
                    },
                    Vector2 {
                        x: p2.x + off_vec.x,
                        y: p2.y + off_vec.y,
                    },
                    &res.separator,
                    w1,
                    None,
                );
            }
        }
        "glow" => {
            set_rgba(
                &res.fx_brush,
                sr,
                sg,
                sb,
                ((style.separator_color.a * 0.35 * 255.0) as u8).max(18),
            );
            unsafe {
                ctx.DrawLine(p1, p2, &res.fx_brush, sw + 6.0, Some(&res.round_stroke));
                ctx.DrawLine(p1, p2, &res.separator, sw, Some(&res.round_stroke));
            }
        }
        "dashed" | "dotted" => unsafe {
            ctx.DrawLine(p1, p2, &res.separator, sw, res.sep_dash_stroke.as_ref());
        },
        _ => unsafe {
            ctx.DrawLine(p1, p2, &res.separator, sw, None);
        },
    }
}

fn draw_scaled_bitmap(
    ctx: &windows::Win32::Graphics::Direct2D::ID2D1DeviceContext,
    bmp: &ID2D1Bitmap1,
    r: RectF,
    scale: f64,
    pos: DockPosition,
    alpha: f32,
) {
    let w = r.width() * scale;
    let h = r.height() * scale;
    let cx = r.center_x();
    let cy = r.center_y();
    let dst = match pos {
        DockPosition::Top => D2D_RECT_F {
            left: (cx - w * 0.5) as f32,
            top: r.y1 as f32,
            right: (cx + w * 0.5) as f32,
            bottom: (r.y1 + h) as f32,
        },
        DockPosition::Left => D2D_RECT_F {
            left: r.x1 as f32,
            top: (cy - h * 0.5) as f32,
            right: (r.x1 + w) as f32,
            bottom: (cy + h * 0.5) as f32,
        },
        DockPosition::Right => D2D_RECT_F {
            left: (r.x2 - w) as f32,
            top: (cy - h * 0.5) as f32,
            right: r.x2 as f32,
            bottom: (cy + h * 0.5) as f32,
        },
        DockPosition::Bottom => D2D_RECT_F {
            left: (cx - w * 0.5) as f32,
            top: (r.y2 - h) as f32,
            right: (cx + w * 0.5) as f32,
            bottom: r.y2 as f32,
        },
    };
    unsafe {
        ctx.DrawBitmap(
            bmp,
            Some(&dst),
            alpha,
            D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
            None,
            None,
        );
    }
}

fn draw_placeholder_item(
    gfx: &GfxContext,
    res: &mut RenderResources,
    item: &DockItemEntry,
    r: RectF,
) {
    let ctx = &gfx.d2d_ctx;
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: r.x1 as f32,
            top: r.y1 as f32,
            right: r.x2 as f32,
            bottom: r.y2 as f32,
        },
        radiusX: (r.height() * 0.24) as f32,
        radiusY: (r.height() * 0.24) as f32,
    };
    unsafe {
        ctx.FillRoundedRectangle(&rr, &res.placeholder_bg);
        ctx.DrawRoundedRectangle(&rr, &res.placeholder_border, 1.2, None);
    }

    let glyph = item
        .name
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    let font_px = (r.height() as f32 * 0.34).round().clamp(11.0, 42.0) as u32;
    if let Some(fmt) = res.get_placeholder_format(gfx, font_px) {
        let utf16: Vec<u16> = glyph.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &utf16,
                &fmt,
                &rr.rect,
                &res.placeholder_fg,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

fn resolve_hover_label(
    item: &DockItemEntry,
    clock_24h: bool,
    battery_cache: &mut BatteryCache,
) -> String {
    match item.layout.kind {
        ItemKind::Clock => {
            let st = unsafe { GetLocalTime() };
            let dias = [
                "Domingo",
                "Lunes",
                "Martes",
                "Miércoles",
                "Jueves",
                "Viernes",
                "Sábado",
            ];
            let meses = [
                "Ene", "Feb", "Mar", "Abr", "May", "Jun", "Jul", "Ago", "Sep", "Oct", "Nov", "Dic",
            ];
            let dia = dias.get(st.wDayOfWeek as usize).copied().unwrap_or("");
            let mes = meses
                .get((st.wMonth as usize).saturating_sub(1))
                .copied()
                .unwrap_or("");
            let time_s = if clock_24h {
                format!("{:02}:{:02}", st.wHour, st.wMinute)
            } else {
                let h12 = match st.wHour % 12 {
                    0 => 12,
                    v => v,
                };
                let ampm = if st.wHour >= 12 { "PM" } else { "AM" };
                format!("{h12}:{:02} {ampm}", st.wMinute)
            };
            format!("{time_s}  •  {dia} {} {mes}", st.wDay)
        }
        ItemKind::Battery => {
            let bi = battery_cache.get();
            if bi.has_battery {
                let chg = if bi.charging { " (Cargando)" } else { "" };
                format!("Batería: {}%{chg}", bi.percent)
            } else {
                "Corriente AC".to_string()
            }
        }
        _ => item.name.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_hover_label(
    gfx: &GfxContext,
    res: &mut RenderResources,
    style: &AppearanceStyle,
    text: &str,
    item_rect: RectF,
    pill: &RectF,
    win_w: f64,
    win_h: f64,
) {
    let needs_rebuild = match res.last_label_layout.as_ref() {
        Some((cached_txt, _, _, _)) => cached_txt != text,
        None => true,
    };
    if needs_rebuild {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let Ok(layout) = (unsafe {
            gfx.dwrite_factory
                .CreateTextLayout(&utf16, &res.label_text_format, 1200.0, 120.0)
        }) else {
            return;
        };
        unsafe {
            let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if unsafe { layout.GetMetrics(&mut metrics) }.is_err() {
            return;
        }
        res.last_label_layout = Some((
            text.to_string(),
            layout,
            f64::from(metrics.width),
            f64::from(metrics.height),
        ));
    }

    let Some((_, ref layout, text_w, text_h)) = res.last_label_layout else {
        return;
    };

    let pad_x = (style.label_font_size * 0.65).max(10.0) as f64;
    let pad_y = (style.label_font_size * 0.30).max(5.0) as f64;
    let lbl_w = (text_w + pad_x * 2.0).min((win_w - 8.0).max(40.0));
    let lbl_h = text_h + pad_y * 2.0;

    let (lbl_x1, lbl_y1) = match style.layout_cfg.position {
        DockPosition::Top => {
            let cx = item_rect.center_x();
            let x1 = (cx - lbl_w * 0.5).clamp(4.0, (win_w - lbl_w - 4.0).max(4.0));
            let y1 = (pill.y2.max(item_rect.y2) + 6.0).min((win_h - lbl_h - 2.0).max(2.0));
            (x1, y1)
        }
        DockPosition::Left => {
            let cy = item_rect.center_y();
            let x1 = (pill.x2.max(item_rect.x2) + 8.0).min((win_w - lbl_w - 4.0).max(4.0));
            let y1 = (cy - lbl_h * 0.5).clamp(4.0, (win_h - lbl_h - 4.0).max(4.0));
            (x1, y1)
        }
        DockPosition::Right => {
            let cy = item_rect.center_y();
            let x2 = (pill.x1.min(item_rect.x1) - 8.0).max(lbl_w + 4.0);
            let y1 = (cy - lbl_h * 0.5).clamp(4.0, (win_h - lbl_h - 4.0).max(4.0));
            ((x2 - lbl_w).max(4.0), y1)
        }
        DockPosition::Bottom => {
            let cx = item_rect.center_x();
            let x1 = (cx - lbl_w * 0.5).clamp(4.0, (win_w - lbl_w - 4.0).max(4.0));
            let y2 = (pill.y1.min(item_rect.y1) - 6.0).max(lbl_h + 2.0);
            (x1, (y2 - lbl_h).max(2.0))
        }
    };
    let lbl_x2 = lbl_x1 + lbl_w;
    let lbl_y2 = lbl_y1 + lbl_h;

    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: lbl_x1 as f32,
            top: lbl_y1 as f32,
            right: lbl_x2 as f32,
            bottom: lbl_y2 as f32,
        },
        radiusX: (lbl_h * 0.30).max(6.0) as f32,
        radiusY: (lbl_h * 0.30).max(6.0) as f32,
    };

    let ctx = &gfx.d2d_ctx;
    if style.label_bg.a > 0.01 {
        unsafe {
            ctx.FillRoundedRectangle(&rr, &res.label_bg);
        }
        if style.label_border.a > 0.01 {
            unsafe {
                ctx.DrawRoundedRectangle(&rr, &res.label_border, 1.0, None);
            }
        }
    }

    unsafe {
        ctx.DrawTextLayout(
            Vector2 {
                x: (lbl_x1 + pad_x) as f32,
                y: (lbl_y1 + pad_y) as f32,
            },
            layout,
            &res.label_fg,
            D2D1_DRAW_TEXT_OPTIONS_NONE,
        );
    }
}

fn update_window_region_mode(
    hwnd: HWND,
    pill: &RectF,
    corner_radius: f64,
    want_expanded: bool,
    expanded_bounds: (i32, i32, i32, i32),
    last_region: &mut Option<RegionMode>,
) {
    let target = if want_expanded {
        RegionMode::Expanded(
            expanded_bounds.0,
            expanded_bounds.1,
            expanded_bounds.2,
            expanded_bounds.3,
        )
    } else {
        RegionMode::RestPill(
            pill.x1.floor() as i32,
            pill.y1.floor() as i32,
            pill.x2.ceil() as i32,
            pill.y2.ceil() as i32,
        )
    };

    if last_region.as_ref() == Some(&target) {
        return;
    }
    *last_region = Some(target);

    let hrgn: HRGN = match target {
        RegionMode::RestPill(x1, y1, x2, y2) => {
            let diam = (corner_radius * 2.0).round() as i32;
            unsafe { CreateRoundRectRgn(x1, y1, x2 + 1, y2 + 1, diam, diam) }
        }
        RegionMode::Expanded(x1, y1, x2, y2) => unsafe { CreateRectRgn(x1, y1, x2 + 1, y2 + 1) },
    };

    if hrgn.is_invalid() {
        return;
    }

    let applied = unsafe { SetWindowRgn(hwnd, Some(hrgn), false) };
    if applied == 0 {
        unsafe {
            let _ = DeleteObject(hrgn.into());
        }
    }
}

fn hit_test_item(rects: &[RectF], x: f64, y: f64) -> Option<usize> {
    rects
        .iter()
        .position(|r| x >= r.x1 && x <= r.x2 && y >= r.y1 && y <= r.y2)
}

fn client_cursor_pos(hwnd: HWND) -> Option<(f64, f64)> {
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
            return Some((f64::from(pt.x), f64::from(pt.y)));
        }
    }
    None
}

fn schedule_clock_timer(hwnd: HWND, one_sec: bool) {
    let st = unsafe { GetLocalTime() };
    let ms = if one_sec {
        (1000u32.saturating_sub(u32::from(st.wMilliseconds))).max(60) + 20
    } else {
        ((60u32.saturating_sub(u32::from(st.wSecond))) * 1000)
            .saturating_sub(u32::from(st.wMilliseconds))
            .max(100)
            + 50
    };
    unsafe {
        let _ = SetTimer(Some(hwnd), TIMER_CLOCK_ID, ms, None);
    }
}

fn primary_monitor_and_work_area() -> (RECT, RECT) {
    let hmon = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut mi = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
        return (mi.rcMonitor, mi.rcWork);
    }
    (
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        },
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        },
    )
}

fn create_dock_window(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    input: &mut WindowInputState,
) -> Result<HWND, String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let class_name = w!("AliothDockbarProtoWnd");
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.ok();

    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wnd_proc),
        hInstance: hinst.into(),
        hIcon: HICON::default(),
        hCursor: cursor.unwrap_or_default(),
        lpszClassName: class_name,
        ..Default::default()
    };

    unsafe {
        RegisterClassExW(&wc);
    }

    let title = HSTRING::from("Alioth Dockbar (Rust)");
    let state_ptr = (input as *mut WindowInputState) as *const c_void;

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
    .map_err(|e| format!("CreateWindowExW falló: {e}"))?;

    Ok(hwnd)
}

unsafe extern "system" fn wnd_proc(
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

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WindowInputState;
    if !ptr.is_null() {
        let state = &mut *ptr;
        if state.shell_hook_msg != 0 && msg == state.shell_hook_msg {
            state.pending_shell_hook = Some(wparam.0);
            return LRESULT(0);
        }
        match msg {
            WM_CREATE => {
                return LRESULT(0);
            }
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                if !state.mouse_inside {
                    state.mouse_entered = true;
                }
                state.mouse_inside = true;
                state.cursor_local_x = Some(x);
                state.cursor_local_y = Some(y);
                state.dirty = true;
                if !state.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if TrackMouseEvent(&mut tme).is_ok() {
                        state.tracking_leave = true;
                    }
                }
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                state.mouse_inside = false;
                state.mouse_left = true;
                state.tracking_leave = false;
                state.dirty = true;
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                state.lbtn_down_at = Some((x, y));
                state.lbtn_is_down = true;
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                state.lbtn_is_down = false;
                state.pending_click = Some((x, y));
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                state.capture_lost = true;
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f64;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f64;
                state.pending_context_menu = Some((x, y));
                return LRESULT(0);
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut c_void);
                let mut drop_pt = POINT::default();
                let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
                let _ = windows::Win32::UI::Shell::DragQueryPoint(hdrop, &mut drop_pt);
                let mut screen_pt = drop_pt;
                let _ = ClientToScreen(hwnd, &mut screen_pt);
                for idx in 0..count {
                    let needed = DragQueryFileW(hdrop, idx, None);
                    if needed > 0 {
                        let mut buf = vec![0u16; (needed as usize) + 2];
                        let got = DragQueryFileW(hdrop, idx, Some(&mut buf));
                        if got > 0 {
                            let path_str = String::from_utf16_lossy(&buf[..got as usize]);
                            state.pending_dropped_files.push((path_str, screen_pt));
                        }
                    }
                }
                DragFinish(hdrop);
                return LRESULT(0);
            }
            WM_TIMER => {
                match wparam.0 {
                    TIMER_CLOCK_ID => state.clock_tick = true,
                    TIMER_AUTOHIDE_WATCH_ID => state.autohide_watch_tick = true,
                    TIMER_GROUP_HOVER_ID => state.group_hover_tick = true,
                    TIMER_FLYOUT_WATCH_ID => state.flyout_watch_tick = true,
                    TIMER_PREVIEW_HOVER_ID => state.preview_hover_tick = true,
                    TIMER_PREVIEW_WATCH_ID => state.preview_watch_tick = true,
                    TIMER_SHELL_RESCAN_ID => state.shell_rescan_tick = true,
                    TIMER_SHOW_DESKTOP_Z_ID => state.show_desktop_z_tick = true,
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_APP_RELOAD_CONFIG => {
                state.reload_config = true;
                return LRESULT(0);
            }
            WM_APP_PREVIEW_EFFECT => {
                state.preview_effect = true;
                return LRESULT(0);
            }
            WM_APP_REVEAL_DOCK => {
                state.reveal_dock = true;
                return LRESULT(0);
            }
            WM_APP_OPEN_SETTINGS => {
                state.open_settings = true;
                return LRESULT(0);
            }
            WM_APP_EDGE_TRIGGER => {
                state.edge_triggered = true;
                return LRESULT(0);
            }
            WM_HOTKEY => {
                let id = wparam.0 as i32;
                if id == HOTKEY_SPOTLIGHT_ID {
                    state.toggle_spotlight = true;
                } else if id == HOTKEY_LAUNCHPAD_ID {
                    state.toggle_launchpad = true;
                }
                return LRESULT(0);
            }
            WM_APP_TEST_SPOTLIGHT => {
                state.toggle_spotlight = true;
                return LRESULT(0);
            }
            WM_APP_TEST_LAUNCHPAD => {
                state.toggle_launchpad = true;
                return LRESULT(0);
            }
            WM_APP_SPOTLIGHT_CLOSE => {
                state.close_spotlight = true;
                return LRESULT(0);
            }
            WM_APP_SPOTLIGHT_ICON => {
                state.poll_spotlight_icons = true;
                return LRESULT(0);
            }
            WM_APP_LAUNCHPAD_CLOSE => {
                state.close_launchpad = true;
                return LRESULT(0);
            }
            WM_APP_LAUNCHPAD_ICON => {
                state.poll_launchpad_icons = true;
                return LRESULT(0);
            }
            WM_APP_MEDIA_UPDATE => {
                state.media_update = true;
                return LRESULT(0);
            }
            WM_DISPLAYCHANGE => {
                state.display_changed = true;
                return LRESULT(0);
            }
            WM_APP_SIDE_PANEL_LEFT_TRIGGER => {
                let tab = wparam.0.checked_sub(1);
                state.side_panel_trigger = Some((PanelSide::Left, tab));
                return LRESULT(0);
            }
            WM_APP_SIDE_PANEL_RIGHT_TRIGGER => {
                let tab = wparam.0.checked_sub(1);
                state.side_panel_trigger = Some((PanelSide::Right, tab));
                return LRESULT(0);
            }
            WM_APP_SIDE_PANEL_CLOSE => {
                state.side_panel_close = Some(PanelSide::from_wparam(wparam.0));
                return LRESULT(0);
            }
            WM_APP_TEST_SIDE_PANEL => {
                state.side_panel_test = Some(PanelSide::from_wparam(wparam.0));
                return LRESULT(0);
            }
            WM_APP_PREVIEW_SIDE_PANEL_ZONE => {
                state.side_panel_preview = Some(PanelSide::from_wparam(wparam.0));
                return LRESULT(0);
            }
            WM_APP_DESKTOP_GROUP_OPEN_POPUP => {
                state.group_popup_open = Some(wparam.0);
                return LRESULT(0);
            }
            WM_APP_DESKTOP_GROUP_CLOSE_POPUP => {
                state.group_popup_close = true;
                return LRESULT(0);
            }
            WM_ALERT_TRAY_MIN..=WM_ALERT_TRAY_MAX => {
                state
                    .time_alert_tray_clicks
                    .push((wparam.0 as u32, lparam.0 as u32));
                return LRESULT(0);
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return LRESULT(0);
            }
            _ => {}
        }
    }

    DefWindowProcW(hwnd, msg, wparam, lparam)
}
