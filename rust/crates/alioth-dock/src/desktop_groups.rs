use crate::desktop_widgets::SharedWidgetRuntime;
use crate::effects::set_rgba;
use crate::gfx::{parse_hex_rgb, GfxContext, WindowSurface};
use crate::icon_extract;
use crate::icons::load_png_bitmap;
use crate::launch::shell_exec;
use crate::menu::{prompt_text_modal, show_dock_menu, MenuEntry, MenuTheme, MenuTile};
use crate::settings_server::{self, WM_APP_RELOAD_CONFIG};
use crate::surface::{paint_surface_d2d, set_native_blur, surface_style_spec, system_dpi_scale};
use alioth_core::config::Config;
use alioth_core::paths::data_dir;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use windows::core::{w, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, ShellExecuteExW, SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows, FindWindowExW, FindWindowW,
    GetCursorPos, GetWindowLongPtrW, LoadCursorW, PostMessageW, RegisterClassExW,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, HICON, HWND_BOTTOM, IDC_ARROW, SWP_NOACTIVATE, SWP_NOSIZE, SW_HIDE, SW_SHOW,
    SW_SHOWNOACTIVATE, WM_ACTIVATE, WM_APP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONUP, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_DESKTOP_GROUP_OPEN_POPUP: u32 = WM_APP + 44;
pub const WM_APP_DESKTOP_GROUP_CLOSE_POPUP: u32 = WM_APP + 45;

const GROUP_CLASS: PCWSTR = w!("AliothDesktopGroupWnd");
const GROUP_POPUP_CLASS: PCWSTR = w!("AliothDesktopGroupPopupWnd");
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;

struct FindDesktopLvCtx {
    listview: HWND,
}

unsafe extern "system" fn enum_find_desktop_lv(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut FindDesktopLvCtx) };
    if let Ok(defview) =
        unsafe { FindWindowExW(Some(hwnd), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }
    {
        if !defview.0.is_null() {
            if let Ok(lv) =
                unsafe { FindWindowExW(Some(defview), None, w!("SysListView32"), PCWSTR::null()) }
            {
                if !lv.0.is_null() {
                    ctx.listview = lv;
                    return BOOL(0);
                }
            }
        }
    }
    BOOL(1)
}

fn find_explorer_desktop_listview() -> Option<HWND> {
    if let Ok(progman) = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()) } {
        if !progman.0.is_null() {
            if let Ok(dv) = unsafe {
                FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null())
            } {
                if !dv.0.is_null() {
                    if let Ok(lv) = unsafe {
                        FindWindowExW(Some(dv), None, w!("SysListView32"), PCWSTR::null())
                    } {
                        if !lv.0.is_null() {
                            return Some(lv);
                        }
                    }
                }
            }
        }
    }
    let mut ctx = FindDesktopLvCtx {
        listview: HWND::default(),
    };
    let _ = unsafe {
        EnumWindows(
            Some(enum_find_desktop_lv),
            LPARAM(&mut ctx as *mut _ as isize),
        )
    };
    if ctx.listview.0.is_null() {
        None
    } else {
        Some(ctx.listview)
    }
}

/// Restaura la visibilidad de los iconos nativos de Explorer (`SysListView32`).
/// Invocado al desactivar Desktop Groups, cerrar el proceso o ejecutar `--desktop-group-recovery`.
pub fn restore_explorer_desktop_icons() {
    if let Some(lv) = find_explorer_desktop_listview() {
        unsafe {
            let _ = ShowWindow(lv, SW_SHOW);
        }
    }
}

fn set_explorer_desktop_icons_visible(visible: bool) {
    if let Some(lv) = find_explorer_desktop_listview() {
        unsafe {
            let _ = ShowWindow(lv, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
}

#[derive(Clone, Debug)]
pub struct GroupEntryItem {
    pub name: String,
    pub target: String,
    pub args: String,
    pub icon_path: String,
}

#[derive(Clone, Debug)]
pub struct DesktopGroupSpec {
    pub id: String,
    pub name: String,
    pub is_group: bool,
    pub x: i32,
    pub y: i32,
    pub items: Vec<GroupEntryItem>,
    pub folder_style: String,
    pub popup_bg_style: String,
    pub bg_rgb: (u8, u8, u8),
    pub bg_alpha: u8,
    pub bg_opacity: f32,
    pub outline_enabled: bool,
    pub outline_rgb: (u8, u8, u8),
    pub outline_width: f32,
    pub show_icon_bg: bool,
    pub card_size: i32,
    pub label_font_size: f32,
    pub align_to_grid: bool,
    pub grid_step_x: i32,
    pub grid_step_y: i32,
    pub grid_origin_x: i32,
    pub grid_origin_y: i32,
    pub dpi: f32,
    pub tooltip_enabled: bool,
    pub tooltip_position: String,
    pub tooltip_font_family: String,
    pub tooltip_font_size: f32,
    pub tooltip_bold: bool,
    pub tooltip_italic: bool,
    pub tooltip_fg: (u8, u8, u8),
    pub tooltip_bg: (u8, u8, u8),
    pub tooltip_bg_opacity: f32,
    pub tooltip_border: (u8, u8, u8),
    pub tooltip_radius: f32,
    pub menu_theme: MenuTheme,
    pub config_path: PathBuf,
}

pub struct DesktopGroupsController {
    specs: Vec<DesktopGroupSpec>,
    cards: HashMap<String, Box<DesktopGroupCard>>,
    popup: Option<Box<DesktopGroupPopup>>,
    hid_native_icons: bool,
}

impl Drop for DesktopGroupsController {
    fn drop(&mut self) {
        if self.hid_native_icons {
            restore_explorer_desktop_icons();
            self.hid_native_icons = false;
        }
    }
}

impl Default for DesktopGroupsController {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopGroupsController {
    pub fn new() -> Self {
        Self {
            specs: Vec::new(),
            cards: HashMap::new(),
            popup: None,
            hid_native_icons: false,
        }
    }

    pub fn dismiss_all(&mut self) {
        self.popup = None;
        self.cards.clear();
        self.specs.clear();
        if self.hid_native_icons {
            restore_explorer_desktop_icons();
            self.hid_native_icons = false;
        }
    }

    pub fn close_popup(&mut self) {
        self.popup = None;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn sync(
        &mut self,
        gfx: &GfxContext,
        cfg: &Config,
        dock_hwnd: HWND,
        config_path: &Path,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let dpi = system_dpi_scale();
        let root = cfg.raw_data();
        let dg = root.get("widgets").and_then(|w| w.get("desktop_groups"));
        let enabled = dg
            .and_then(|o| o.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !enabled {
            self.dismiss_all();
            return;
        }

        let hide_native = y_offset < 1500
            && dg
                .and_then(|o| o.get("hide_native_desktop_icons"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        if hide_native && !self.hid_native_icons {
            set_explorer_desktop_icons_visible(false);
            self.hid_native_icons = true;
        } else if !hide_native && self.hid_native_icons {
            restore_explorer_desktop_icons();
            self.hid_native_icons = false;
        }

        let raw_icon_sz = dg
            .and_then(|o| o.get("desktop_icon_size"))
            .and_then(|v| v.as_i64())
            .unwrap_or(48)
            .clamp(32, 96) as f32;
        let raw_scale = dg
            .and_then(|o| o.get("group_icon_scale"))
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0);
        let icon_scale = if raw_scale > 3.0 {
            (raw_scale / 100.0).clamp(0.7, 1.6) as f32
        } else {
            raw_scale.clamp(0.7, 1.6) as f32
        };
        let folder_style = dg
            .and_then(|o| o.get("group_folder_style"))
            .and_then(|v| v.as_str())
            .unwrap_or("glass")
            .trim()
            .to_ascii_lowercase();
        let popup_bg_style = dg
            .and_then(|o| o.get("group_background_style"))
            .and_then(|v| v.as_str())
            .unwrap_or("cristal")
            .trim()
            .to_ascii_lowercase();
        let bg_hex = dg
            .and_then(|o| o.get("group_background_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("#263953");
        let bg_op = dg
            .and_then(|o| o.get("group_background_opacity"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.92)
            .clamp(0.15, 1.0) as f32;
        let out_en = dg
            .and_then(|o| o.get("group_outline_enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let out_hex = dg
            .and_then(|o| o.get("group_outline_color"))
            .and_then(|v| v.as_str())
            .unwrap_or("#7dd3fc");
        let out_w = dg
            .and_then(|o| o.get("group_outline_width"))
            .and_then(|v| v.as_f64())
            .unwrap_or(1.2)
            .clamp(0.5, 4.0) as f32;
        let show_icon_bg = dg
            .and_then(|o| o.get("show_icon_background"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let show_extensions = dg
            .and_then(|o| o.get("show_extensions"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let show_recycle_bin = dg
            .and_then(|o| o.get("show_recycle_bin"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let align_to_grid = dg
            .and_then(|o| o.get("align_to_grid"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let spacing_x = dg
            .and_then(|o| o.get("spacing_x"))
            .and_then(|v| v.as_i64())
            .unwrap_or(16)
            .clamp(4, 80) as f32;
        let spacing_y = dg
            .and_then(|o| o.get("spacing_y"))
            .and_then(|v| v.as_i64())
            .unwrap_or(16)
            .clamp(4, 80) as f32;
        let label_sz = (dg
            .and_then(|o| o.get("label_font_size"))
            .and_then(|v| v.as_f64())
            .unwrap_or(11.0)
            .clamp(8.0, 18.0) as f32)
            * dpi;

        // Tooltip styling (widgets.desktop_groups.tooltip_* con fallback a folder_tooltip_*)
        let tooltip_enabled = dg
            .and_then(|o| o.get("tooltip_enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let tooltip_position = dg
            .and_then(|o| o.get("tooltip_position"))
            .and_then(|v| v.as_str())
            .unwrap_or("above")
            .trim()
            .to_ascii_lowercase();
        let tooltip_custom = dg
            .and_then(|o| o.get("tooltip_custom_style"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let tooltip_font_family = if tooltip_custom {
            dg.and_then(|o| o.get("tooltip_label_font_family"))
                .and_then(|v| v.as_str())
                .unwrap_or("Segoe UI")
        } else {
            "Segoe UI"
        }
        .to_string();
        let tooltip_font_size = (dg
            .and_then(|o| o.get("tooltip_label_font_size"))
            .or_else(|| dg.and_then(|o| o.get("tooltip_font_size")))
            .and_then(|v| v.as_f64())
            .unwrap_or(11.0)
            .clamp(8.0, 22.0) as f32)
            * dpi;
        let tooltip_bold = tooltip_custom
            && dg
                .and_then(|o| o.get("tooltip_label_bold"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        let tooltip_italic = tooltip_custom
            && dg
                .and_then(|o| o.get("tooltip_label_italic"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
        let tooltip_fg_hex = if tooltip_custom {
            dg.and_then(|o| o.get("tooltip_label_fg"))
                .or_else(|| dg.and_then(|o| o.get("tooltip_fg_color")))
                .and_then(|v| v.as_str())
                .unwrap_or("#ffffff")
        } else {
            root.get("folder_tooltip_fg")
                .and_then(|v| v.as_str())
                .unwrap_or("#ffffff")
        };
        let tooltip_bg_hex = if tooltip_custom {
            dg.and_then(|o| o.get("tooltip_label_bg"))
                .or_else(|| dg.and_then(|o| o.get("tooltip_bg_color")))
                .and_then(|v| v.as_str())
                .unwrap_or("#121318")
        } else {
            root.get("folder_tooltip_bg")
                .and_then(|v| v.as_str())
                .unwrap_or("#080a10")
        };
        let tooltip_border_hex = dg
            .and_then(|o| o.get("tooltip_border_color"))
            .and_then(|v| v.as_str())
            .or_else(|| root.get("folder_tooltip_border").and_then(|v| v.as_str()))
            .unwrap_or("#60a5fa");
        let tooltip_bg_opacity = (if tooltip_custom {
            dg.and_then(|o| o.get("tooltip_label_bg_opacity"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.92)
        } else {
            root.get("folder_tooltip_opacity")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.95)
        })
        .clamp(0.2, 1.0) as f32;
        let tooltip_radius = (root
            .get("folder_tooltip_radius")
            .and_then(|v| v.as_f64())
            .unwrap_or(9.0)
            .clamp(4.0, 20.0) as f32)
            * dpi;
        let tooltip_fg = parse_hex_rgb(tooltip_fg_hex);
        let tooltip_bg = parse_hex_rgb(tooltip_bg_hex);
        let tooltip_border = parse_hex_rgb(tooltip_border_hex);

        let custom_icons = dg
            .and_then(|o| o.get("custom_icons"))
            .and_then(|v| v.as_object());
        let bg_rgb = parse_hex_rgb(bg_hex);
        let out_rgb = parse_hex_rgb(out_hex);
        let bg_alpha = (bg_op * 235.0).round() as u8;
        let card_size = (((raw_icon_sz + 38.0) * icon_scale) * dpi)
            .round()
            .clamp(76.0 * dpi, 168.0 * dpi) as i32;
        let grid_step_x = (card_size + (spacing_x * dpi).round() as i32).max(card_size + 8);
        let grid_step_y =
            (card_size + (28.0 * dpi).round() as i32 + (spacing_y * dpi).round() as i32)
                .max(card_size + 28);
        let grid_origin_x = (24.0 * dpi).round() as i32;
        let grid_origin_y = (24.0 * dpi).round() as i32;

        let positions = dg
            .and_then(|o| o.get("positions"))
            .and_then(|v| v.as_object());
        let groups = dg
            .and_then(|o| o.get("groups"))
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let mut next_specs = Vec::new();
        let mut active_ids = Vec::new();
        let mut grouped_targets: HashSet<String> = HashSet::new();

        for (idx, g) in groups.iter().enumerate() {
            let gid = g
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string();
            let gid = if gid.is_empty() {
                format!("group_{idx}")
            } else {
                gid
            };
            let gname = g
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Grupo")
                .to_string();
            let pos_obj = positions
                .and_then(|m| m.get(&gid))
                .and_then(|v| v.as_object());
            let default_x = grid_origin_x + (idx as i32) * grid_step_x;
            let default_y = grid_origin_y;
            let raw_x = pos_obj
                .and_then(|p| p.get("x"))
                .and_then(|v| v.as_i64())
                .map(|v| v as i32)
                .unwrap_or(default_x);
            let raw_y = pos_obj
                .and_then(|p| p.get("y"))
                .and_then(|v| v.as_i64())
                .map(|v| v as i32)
                .unwrap_or(default_y);
            let y = raw_y + if y_offset >= 1500 { y_offset } else { 0 };

            let items_arr = g
                .get("items")
                .or_else(|| g.get("children"))
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let items: Vec<GroupEntryItem> = items_arr
                .iter()
                .map(|it| {
                    let target = it
                        .get("target")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if !target.trim().is_empty() {
                        grouped_targets.insert(target.trim().to_ascii_lowercase());
                    }
                    let raw_icon = it
                        .get("icon_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let icon_path = if raw_icon.is_empty() {
                        custom_icons
                            .and_then(|m| m.get(&target).and_then(|v| v.as_str()))
                            .unwrap_or("")
                            .to_string()
                    } else {
                        raw_icon
                    };
                    GroupEntryItem {
                        name: it
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Elemento")
                            .to_string(),
                        target,
                        args: it
                            .get("args")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        icon_path,
                    }
                })
                .collect();

            active_ids.push(gid.clone());
            next_specs.push(DesktopGroupSpec {
                id: gid,
                name: gname,
                is_group: true,
                x: raw_x,
                y,
                items,
                folder_style: folder_style.clone(),
                popup_bg_style: popup_bg_style.clone(),
                bg_rgb,
                bg_alpha,
                bg_opacity: bg_op,
                outline_enabled: out_en,
                outline_rgb: out_rgb,
                outline_width: out_w * dpi,
                show_icon_bg,
                card_size,
                label_font_size: label_sz,
                align_to_grid,
                grid_step_x,
                grid_step_y,
                grid_origin_x,
                grid_origin_y,
                dpi,
                tooltip_enabled,
                tooltip_position: tooltip_position.clone(),
                tooltip_font_family: tooltip_font_family.clone(),
                tooltip_font_size,
                tooltip_bold,
                tooltip_italic,
                tooltip_fg,
                tooltip_bg,
                tooltip_bg_opacity,
                tooltip_border,
                tooltip_radius,
                menu_theme: MenuTheme::from_config(cfg),
                config_path: config_path.to_path_buf(),
            });
        }

        // Opcional: iconos sueltos del escritorio cuando el usuario oculta los iconos nativos de Explorer
        if hide_native {
            let mut loose =
                scan_desktop_loose_items(&grouped_targets, show_extensions, custom_icons);
            if show_recycle_bin {
                loose.insert(
                    0,
                    GroupEntryItem {
                        name: "Papelera".to_string(),
                        target: "shell:RecycleBinFolder".to_string(),
                        args: String::new(),
                        icon_path: String::new(),
                    },
                );
            }
            for (li, entry) in loose.into_iter().take(24).enumerate() {
                let lid = format!("desk_{}", entry.name.to_ascii_lowercase());
                let pos_obj = positions
                    .and_then(|m| m.get(&lid))
                    .and_then(|v| v.as_object());
                let col = (li / 6) as i32;
                let row = ((li % 6) + 1) as i32;
                let raw_x = pos_obj
                    .and_then(|p| p.get("x"))
                    .and_then(|v| v.as_i64())
                    .map(|v| v as i32)
                    .unwrap_or(grid_origin_x + col * grid_step_x);
                let raw_y = pos_obj
                    .and_then(|p| p.get("y"))
                    .and_then(|v| v.as_i64())
                    .map(|v| v as i32)
                    .unwrap_or(grid_origin_y + row * grid_step_y);
                active_ids.push(lid.clone());
                next_specs.push(DesktopGroupSpec {
                    id: lid,
                    name: entry.name.clone(),
                    is_group: false,
                    x: raw_x,
                    y: raw_y,
                    items: vec![entry],
                    folder_style: folder_style.clone(),
                    popup_bg_style: popup_bg_style.clone(),
                    bg_rgb,
                    bg_alpha,
                    bg_opacity: bg_op,
                    outline_enabled: out_en,
                    outline_rgb: out_rgb,
                    outline_width: out_w * dpi,
                    show_icon_bg,
                    card_size,
                    label_font_size: label_sz,
                    align_to_grid,
                    grid_step_x,
                    grid_step_y,
                    grid_origin_x,
                    grid_origin_y,
                    dpi,
                    tooltip_enabled,
                    tooltip_position: tooltip_position.clone(),
                    tooltip_font_family: tooltip_font_family.clone(),
                    tooltip_font_size,
                    tooltip_bold,
                    tooltip_italic,
                    tooltip_fg,
                    tooltip_bg,
                    tooltip_bg_opacity,
                    tooltip_border,
                    tooltip_radius,
                    menu_theme: MenuTheme::from_config(cfg),
                    config_path: config_path.to_path_buf(),
                });
            }
        }

        self.cards.retain(|k, _| active_ids.contains(k));
        self.specs = next_specs;

        for (idx, spec) in self.specs.iter().enumerate() {
            if let Some(card) = self.cards.get_mut(&spec.id) {
                card.sync_spec(gfx, idx, spec.clone(), log);
            } else {
                match DesktopGroupCard::create(
                    gfx,
                    dock_hwnd,
                    config_path.to_path_buf(),
                    idx,
                    spec.clone(),
                    runtime as *mut SharedWidgetRuntime,
                    y_offset,
                    log,
                ) {
                    Ok(c) => {
                        self.cards.insert(spec.id.clone(), c);
                    }
                    Err(e) => {
                        log(&format!(
                            "[DESKGROUP] Error creando tarjeta '{}': {e}",
                            spec.name
                        ));
                    }
                }
            }
        }
    }

    pub fn open_popup_by_index(
        &mut self,
        idx: usize,
        gfx: &GfxContext,
        dock_hwnd: HWND,
        runtime: &mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) {
        let Some(spec) = self.specs.get(idx).cloned() else {
            return;
        };
        if !spec.is_group {
            if let Some(it) = spec.items.first() {
                if !it.target.is_empty() {
                    let _ = shell_exec("open", &it.target, &it.args, &it.name, log);
                }
            }
            return;
        }
        if let Some(p) = self.popup.as_ref() {
            if p.spec.id == spec.id {
                self.popup = None;
                return;
            }
        }
        self.popup = None;
        match DesktopGroupPopup::create(
            gfx,
            dock_hwnd,
            spec,
            runtime as *mut SharedWidgetRuntime,
            y_offset,
            log,
        ) {
            Ok(p) => self.popup = Some(p),
            Err(e) => log(&format!("[DESKGROUP] Error creando popup: {e}")),
        }
    }
}

fn scan_desktop_loose_items(
    grouped_targets: &HashSet<String>,
    show_extensions: bool,
    custom_icons: Option<&serde_json::Map<String, serde_json::Value>>,
) -> Vec<GroupEntryItem> {
    let mut dirs = Vec::new();
    if let Ok(profile) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(profile).join("Desktop"));
    }
    if let Ok(public) = std::env::var("PUBLIC") {
        dirs.push(PathBuf::from(public).join("Desktop"));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let fname = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            if fname.is_empty()
                || fname.eq_ignore_ascii_case("desktop.ini")
                || fname.starts_with('.')
            {
                continue;
            }
            let target = p.to_string_lossy().to_string();
            let tlow = target.to_ascii_lowercase();
            if grouped_targets.contains(&tlow) || !seen.insert(tlow) {
                continue;
            }
            let display_name = if show_extensions || p.is_dir() {
                fname.clone()
            } else {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&fname)
                    .to_string()
            };
            let icon_path = custom_icons
                .and_then(|m| {
                    m.get(&target)
                        .or_else(|| m.get(&fname))
                        .and_then(|v| v.as_str())
                })
                .unwrap_or("")
                .to_string();
            out.push(GroupEntryItem {
                name: display_name,
                target,
                args: String::new(),
                icon_path,
            });
        }
    }
    out
}

fn load_item_bmp(
    gfx: &GfxContext,
    it: &GroupEntryItem,
    runtime: *mut SharedWidgetRuntime,
    log: &mut dyn FnMut(&str),
) -> Option<ID2D1Bitmap1> {
    let rt = unsafe { &mut *runtime };
    let key = format!(
        "{}|{}|{}",
        it.icon_path.trim().to_ascii_lowercase(),
        it.target.trim().to_ascii_lowercase(),
        it.args.trim()
    );
    if let Some(b) = rt.icon_bitmaps.get(&key) {
        return Some(b.clone());
    }
    let wic: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }.ok()?;
    if !it.icon_path.trim().is_empty() {
        let (bmp, _) = load_png_bitmap(&wic, &gfx.d2d_ctx, &it.icon_path, 64, log);
        if let Some(b) = bmp {
            rt.icon_bitmaps.insert(key, b.clone());
            return Some(b);
        }
    }
    if !it.target.trim().is_empty() {
        let cache = data_dir().join("cache").join("icons");
        if let Some(png) = icon_extract::extract_icon_to_png(&it.target, &it.args, &cache, 64) {
            let s = png.to_string_lossy().to_string();
            let (bmp, _) = load_png_bitmap(&wic, &gfx.d2d_ctx, &s, 64, log);
            if let Some(b) = bmp {
                rt.icon_bitmaps.insert(key, b.clone());
                return Some(b);
            }
        }
    }
    None
}

struct DesktopGroupCard {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    config_path: PathBuf,
    idx: usize,
    spec: DesktopGroupSpec,
    runtime: *mut SharedWidgetRuntime,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    y_offset: i32,
    w: i32,
    h: i32,
    x: i32,
    y: i32,
    dragging: bool,
    moved: bool,
    drag_start_cursor: POINT,
    drag_start_win: (i32, i32),
    hovered: bool,
    tracking_mouse: bool,
}

impl Drop for DesktopGroupCard {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl DesktopGroupCard {
    #[allow(clippy::too_many_arguments)]
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        config_path: PathBuf,
        idx: usize,
        spec: DesktopGroupSpec,
        runtime: *mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) -> Result<Box<Self>, String> {
        ensure_group_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let w = spec.card_size;
        let h = spec.card_size + (26.0 * spec.dpi).round() as i32;
        let x = spec.x;
        let y = spec.y;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP,
                GROUP_CLASS,
                w!("Alioth Desktop Group"),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(deskgroup): {e}"))?;

        let surface = gfx.create_window_surface(hwnd, w as u32, h as u32)?;
        let brush = unsafe {
            surface.d2d_ctx.CreateSolidColorBrush(
                &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(deskgroup): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;

        let mut card = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            config_path,
            idx,
            spec,
            runtime,
            surface,
            brush,
            stroke,
            y_offset,
            w,
            h,
            x,
            y,
            dragging: false,
            moved: false,
            drag_start_cursor: POINT::default(),
            drag_start_win: (x, y),
            hovered: false,
            tracking_mouse: false,
        });
        let ptr = (&mut *card as *mut Self) as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = SetWindowPos(hwnd, Some(HWND_BOTTOM), x, y, w, h, SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        card.render(log);
        Ok(card)
    }

    fn sync_spec(
        &mut self,
        gfx: &GfxContext,
        idx: usize,
        spec: DesktopGroupSpec,
        log: &mut dyn FnMut(&str),
    ) {
        self.idx = idx;
        let nw = spec.card_size;
        let nh = spec.card_size + (26.0 * spec.dpi).round() as i32;
        let nx = spec.x;
        let ny = spec.y;
        let size_changed = nw != self.w || nh != self.h;
        let pos_changed = nx != self.x || ny != self.y;
        self.spec = spec;
        if (size_changed || pos_changed) && !self.dragging {
            self.x = nx;
            self.y = ny;
            self.w = nw;
            self.h = nh;
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_BOTTOM), nx, ny, nw, nh, SWP_NOACTIVATE);
            }
            if size_changed {
                let _ = gfx.resize_surface(&self.surface, nw as u32, nh as u32);
            }
        }
        self.render(log);
    }

    fn render(&self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let d = self.spec.dpi;
        let w = self.w as f32;
        let pad_out = 4.0 * d;
        let box_s = (w - pad_out * 2.0).max(24.0);
        let box_rect = D2D_RECT_F {
            left: pad_out,
            top: pad_out,
            right: pad_out + box_s,
            bottom: pad_out + box_s,
        };
        let rad = if self.spec.folder_style == "circle" {
            box_s * 0.5
        } else {
            16.0 * d
        };
        let rr = D2D1_ROUNDED_RECT {
            rect: box_rect,
            radiusX: rad,
            radiusY: rad,
        };
        if self.spec.is_group || self.spec.show_icon_bg {
            let fill_a = match self.spec.folder_style.as_str() {
                "outline" => 26,
                "acrylic" => self.spec.bg_alpha.min(180),
                _ => self.spec.bg_alpha,
            };
            set_rgba(
                &self.brush,
                self.spec.bg_rgb.0,
                self.spec.bg_rgb.1,
                self.spec.bg_rgb.2,
                fill_a,
            );
            unsafe {
                ctx.FillRoundedRectangle(&rr, &self.brush);
            }
            if self.spec.outline_enabled || self.spec.folder_style == "outline" || self.hovered {
                set_rgba(
                    &self.brush,
                    self.spec.outline_rgb.0,
                    self.spec.outline_rgb.1,
                    self.spec.outline_rgb.2,
                    if self.hovered { 248 } else { 210 },
                );
                unsafe {
                    ctx.DrawRoundedRectangle(
                        &rr,
                        &self.brush,
                        if self.hovered {
                            self.spec.outline_width + 0.6 * d
                        } else {
                            self.spec.outline_width
                        },
                        Some(&self.stroke),
                    );
                }
            }
        }

        let gfx = unsafe { &*self.gfx };
        if self.spec.is_group {
            // 2x2 mini iconos
            let pad = 10.0 * d;
            let gap = 6.0 * d;
            let cell = ((box_s - pad * 2.0 - gap) * 0.5).max(8.0);
            for (i, it) in self.spec.items.iter().take(4).enumerate() {
                let col = (i % 2) as f32;
                let row = (i / 2) as f32;
                let r = D2D_RECT_F {
                    left: box_rect.left + pad + col * (cell + gap),
                    top: box_rect.top + pad + row * (cell + gap),
                    right: box_rect.left + pad + col * (cell + gap) + cell,
                    bottom: box_rect.top + pad + row * (cell + gap) + cell,
                };
                if let Some(bmp) = load_item_bmp(gfx, it, self.runtime, log) {
                    unsafe {
                        ctx.DrawBitmap(
                            &bmp,
                            Some(&r),
                            1.0,
                            D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                            None,
                            None,
                        );
                    }
                } else {
                    set_rgba(&self.brush, 255, 255, 255, 45);
                    unsafe {
                        ctx.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: 6.0 * d,
                                radiusY: 6.0 * d,
                            },
                            &self.brush,
                        );
                    }
                }
            }
        } else if let Some(it) = self.spec.items.first() {
            let ip = 12.0 * d;
            let r = D2D_RECT_F {
                left: box_rect.left + ip,
                top: box_rect.top + ip,
                right: box_rect.right - ip,
                bottom: box_rect.bottom - ip,
            };
            if let Some(bmp) = load_item_bmp(gfx, it, self.runtime, log) {
                unsafe {
                    ctx.DrawBitmap(
                        &bmp,
                        Some(&r),
                        1.0,
                        D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                        None,
                        None,
                    );
                }
            }
        }

        // Etiqueta inferior
        if let Ok(fmt) = gfx.create_text_format("Segoe UI", self.spec.label_font_size, true, false)
        {
            unsafe {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                set_rgba(&self.brush, 248, 250, 252, 240);
                let u16s: Vec<u16> = self.spec.name.encode_utf16().collect();
                ctx.DrawText(
                    &u16s,
                    &fmt,
                    &D2D_RECT_F {
                        left: 2.0,
                        top: box_rect.bottom + 2.0 * d,
                        right: w - 2.0,
                        bottom: self.h as f32,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let _ = self.surface.end_draw_and_present();
    }
}

struct DesktopGroupPopup {
    hwnd: HWND,
    dock_hwnd: HWND,
    gfx: *const GfxContext,
    spec: DesktopGroupSpec,
    runtime: *mut SharedWidgetRuntime,
    surface: WindowSurface,
    brush: ID2D1SolidColorBrush,
    stroke: ID2D1StrokeStyle,
    w: i32,
    h: i32,
    hovered_idx: Option<usize>,
    tracking_mouse: bool,
}

impl Drop for DesktopGroupPopup {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl DesktopGroupPopup {
    fn create(
        gfx: &GfxContext,
        dock_hwnd: HWND,
        spec: DesktopGroupSpec,
        runtime: *mut SharedWidgetRuntime,
        y_offset: i32,
        log: &mut dyn FnMut(&str),
    ) -> Result<Box<Self>, String> {
        ensure_popup_class()?;
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let d = spec.dpi;
        let count = spec.items.len().max(1);
        let cols = count.clamp(2, 4);
        let rows = count.div_ceil(cols).clamp(1, 4);
        let w = (((cols as f32 * 86.0 + 32.0) * d).round() as i32).max((220.0 * d).round() as i32);
        let extra_tip_h = if spec.tooltip_enabled { 40.0 } else { 0.0 };
        let h = (((rows as f32 * 78.0 + 54.0 + extra_tip_h) * d).round() as i32)
            .max((150.0 * d).round() as i32);

        let pt = POINT {
            x: spec.x,
            y: spec.y,
        };
        let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
        let work = mi.rcWork;
        let x = spec
            .x
            .clamp(work.left + 8, (work.right - w - 8).max(work.left + 8));
        let y = if y_offset >= 1500 {
            spec.y + spec.card_size + 8
        } else {
            (spec.y + spec.card_size + 8)
                .clamp(work.top + 8, (work.bottom - h - 8).max(work.top + 8))
        };

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                GROUP_POPUP_CLASS,
                w!("Alioth Desktop Group Popup"),
                WS_POPUP,
                x,
                y,
                w,
                h,
                None,
                None,
                Some(hinst.into()),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(deskgroup popup): {e}"))?;

        let surface = gfx.create_window_surface(hwnd, w as u32, h as u32)?;
        let brush = unsafe {
            surface.d2d_ctx.CreateSolidColorBrush(
                &windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(deskgroup popup): {e}"))?;
        let stroke = gfx.create_round_stroke_style()?;

        let mut pop = Box::new(Self {
            hwnd,
            dock_hwnd,
            gfx: gfx as *const GfxContext,
            spec,
            runtime,
            surface,
            brush,
            stroke,
            w,
            h,
            hovered_idx: None,
            tracking_mouse: false,
        });
        let ptr = (&mut *pop as *mut Self) as isize;
        let sspec = surface_style_spec(&pop.spec.popup_bg_style, false);
        set_native_blur(
            hwnd,
            sspec.wants_blur && pop.spec.bg_opacity > 0.02,
            Some((w, h, (sspec.radius * pop.spec.dpi).round() as i32)),
        );
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        pop.render(log);
        Ok(pop)
    }

    fn render(&self, log: &mut dyn FnMut(&str)) {
        self.surface.begin_draw();
        let ctx = &self.surface.d2d_ctx;
        let gfx = unsafe { &*self.gfx };
        let d = self.spec.dpi;
        let w = self.w as f32;
        let h = self.h as f32;
        let panel_rect = D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: w - 1.0,
            bottom: h - 1.0,
        };
        paint_surface_d2d(
            ctx,
            &self.brush,
            &self.stroke,
            panel_rect,
            &self.spec.popup_bg_style,
            self.spec.bg_opacity,
            "",
            None,
            0.0,
            false,
            d,
        );

        if let Ok(fmt) = gfx.create_text_format("Segoe UI", 13.0 * d, true, false) {
            unsafe {
                let _ = fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                set_rgba(&self.brush, 248, 250, 252, 245);
                let u16s: Vec<u16> = self.spec.name.encode_utf16().collect();
                ctx.DrawText(
                    &u16s,
                    &fmt,
                    &D2D_RECT_F {
                        left: 16.0 * d,
                        top: 8.0 * d,
                        right: w - 16.0 * d,
                        bottom: 36.0 * d,
                    },
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let cols = self.spec.items.len().clamp(2, 4);
        let cw = (w - 24.0 * d) / (cols as f32);
        let ico_sz = 38.0 * d;
        for (i, it) in self.spec.items.iter().enumerate() {
            let col = i % cols;
            let row = i / cols;
            let x1 = 12.0 * d + (col as f32) * cw;
            let y1 = 44.0 * d + (row as f32) * (76.0 * d);
            if self.hovered_idx == Some(i) {
                let cell_r = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: x1 + 2.0 * d,
                        top: y1,
                        right: x1 + cw - 2.0 * d,
                        bottom: y1 + 70.0 * d,
                    },
                    radiusX: 10.0 * d,
                    radiusY: 10.0 * d,
                };
                set_rgba(&self.brush, 255, 255, 255, 28);
                unsafe {
                    ctx.FillRoundedRectangle(&cell_r, &self.brush);
                }
                set_rgba(
                    &self.brush,
                    self.spec.tooltip_border.0,
                    self.spec.tooltip_border.1,
                    self.spec.tooltip_border.2,
                    115,
                );
                unsafe {
                    ctx.DrawRoundedRectangle(&cell_r, &self.brush, 1.0 * d, Some(&self.stroke));
                }
            }
            let icon_r = D2D_RECT_F {
                left: x1 + (cw - ico_sz) * 0.5,
                top: y1 + 4.0 * d,
                right: x1 + (cw + ico_sz) * 0.5,
                bottom: y1 + 4.0 * d + ico_sz,
            };
            if let Some(bmp) = load_item_bmp(gfx, it, self.runtime, log) {
                unsafe {
                    ctx.DrawBitmap(
                        &bmp,
                        Some(&icon_r),
                        1.0,
                        D2D1_INTERPOLATION_MODE_MULTI_SAMPLE_LINEAR,
                        None,
                        None,
                    );
                }
            }
            if let Ok(lfmt) = gfx.create_text_format("Segoe UI", 10.0 * d, false, false) {
                unsafe {
                    let _ = lfmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    let _ = lfmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    let _ = lfmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                    set_rgba(&self.brush, 226, 232, 240, 235);
                    let u16s: Vec<u16> = it.name.encode_utf16().collect();
                    ctx.DrawText(
                        &u16s,
                        &lfmt,
                        &D2D_RECT_F {
                            left: x1 + 2.0 * d,
                            top: y1 + 46.0 * d,
                            right: x1 + cw - 2.0 * d,
                            bottom: y1 + 68.0 * d,
                        },
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        // Tooltip estilizado al pasar el ratón sobre un elemento del grupo
        if self.spec.tooltip_enabled {
            if let Some(hidx) = self.hovered_idx {
                if let Some(it) = self.spec.items.get(hidx) {
                    let tip_h = (36.0 * d).max(self.spec.tooltip_font_size + 22.0 * d);
                    let tip_pad = 10.0 * d;
                    let hrow = hidx / cols;
                    let cell_top = 44.0 * d + (hrow as f32) * (76.0 * d);
                    let tip_top = if self.spec.tooltip_position == "below" {
                        (cell_top + 72.0 * d).clamp(40.0 * d, (h - tip_h - 8.0 * d).max(40.0 * d))
                    } else if cell_top >= 40.0 * d + tip_h + 6.0 * d {
                        cell_top - tip_h - 4.0 * d
                    } else {
                        (h - tip_h - 8.0 * d).max(40.0 * d)
                    };
                    let tip_rect = D2D_RECT_F {
                        left: tip_pad,
                        top: tip_top,
                        right: w - tip_pad,
                        bottom: tip_top + tip_h,
                    };
                    let tip_rr = D2D1_ROUNDED_RECT {
                        rect: tip_rect,
                        radiusX: self.spec.tooltip_radius,
                        radiusY: self.spec.tooltip_radius,
                    };
                    let bg_a = (self.spec.tooltip_bg_opacity * 255.0).round() as u8;
                    set_rgba(
                        &self.brush,
                        self.spec.tooltip_bg.0,
                        self.spec.tooltip_bg.1,
                        self.spec.tooltip_bg.2,
                        bg_a,
                    );
                    unsafe {
                        ctx.FillRoundedRectangle(&tip_rr, &self.brush);
                    }
                    set_rgba(
                        &self.brush,
                        self.spec.tooltip_border.0,
                        self.spec.tooltip_border.1,
                        self.spec.tooltip_border.2,
                        185,
                    );
                    unsafe {
                        ctx.DrawRoundedRectangle(&tip_rr, &self.brush, 1.1 * d, Some(&self.stroke));
                    }
                    if let Ok(tfmt) = gfx.create_text_format(
                        &self.spec.tooltip_font_family,
                        self.spec.tooltip_font_size,
                        self.spec.tooltip_bold,
                        self.spec.tooltip_italic,
                    ) {
                        unsafe {
                            let _ = tfmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                            let _ = tfmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                            let _ = tfmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            set_rgba(
                                &self.brush,
                                self.spec.tooltip_fg.0,
                                self.spec.tooltip_fg.1,
                                self.spec.tooltip_fg.2,
                                248,
                            );
                            let u16s: Vec<u16> = it.name.encode_utf16().collect();
                            ctx.DrawText(
                                &u16s,
                                &tfmt,
                                &D2D_RECT_F {
                                    left: tip_rect.left + 10.0 * d,
                                    top: tip_rect.top + 2.0 * d,
                                    right: tip_rect.right - 10.0 * d,
                                    bottom: tip_rect.top + tip_h * 0.56,
                                },
                                &self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                    let detail = if it.target.trim().is_empty() {
                        "Elemento del grupo"
                    } else {
                        it.target.trim()
                    };
                    if let Ok(dfmt) = gfx.create_text_format("Segoe UI", 9.0 * d, false, false) {
                        unsafe {
                            let _ = dfmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
                            let _ = dfmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                            let _ = dfmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
                            set_rgba(&self.brush, 148, 163, 184, 230);
                            let u16s: Vec<u16> = detail.encode_utf16().collect();
                            ctx.DrawText(
                                &u16s,
                                &dfmt,
                                &D2D_RECT_F {
                                    left: tip_rect.left + 10.0 * d,
                                    top: tip_rect.top + tip_h * 0.50,
                                    right: tip_rect.right - 10.0 * d,
                                    bottom: tip_rect.bottom - 2.0 * d,
                                },
                                &self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }
            }
        }
        let _ = self.surface.end_draw_and_present();
    }
}

fn ensure_group_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(group_card_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: GROUP_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothDesktopGroupWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

fn ensure_popup_class() -> Result<(), String> {
    static INIT: OnceLock<Result<(), String>> = OnceLock::new();
    INIT.get_or_init(|| {
        let hinst =
            unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let cursor =
            unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("LoadCursorW: {e}"))?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(group_popup_wndproc),
            hInstance: hinst.into(),
            hIcon: HICON::default(),
            hCursor: cursor,
            lpszClassName: GROUP_POPUP_CLASS,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(AliothDesktopGroupPopupWnd) falló".to_string());
        }
        Ok(())
    })
    .clone()
}

fn open_item_location(target: &str, log: &mut dyn FnMut(&str)) {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return;
    }
    let arg = format!("/select,\"{trimmed}\"");
    let _ = shell_exec("open", "explorer.exe", &arg, "Ubicación", log);
}

fn show_item_properties(owner: HWND, target: &str) {
    let trimmed = target.trim();
    if trimmed.is_empty() || trimmed.starts_with("shell:") {
        return;
    }
    let h_verb = HSTRING::from("properties");
    let h_file = HSTRING::from(trimmed);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd: owner,
        lpVerb: PCWSTR(h_verb.as_ptr()),
        lpFile: PCWSTR(h_file.as_ptr()),
        nShow: SW_SHOW.0,
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut info);
    }
}

const CMD_DG_OPEN: usize = 1;
const CMD_DG_CONFIG: usize = 2;
const CMD_DG_EMPTY_BIN: usize = 3;
const CMD_DG_SHOW_EXPLORER: usize = 4;
const CMD_DG_PROPERTIES: usize = 5;
const CMD_DG_ALIGN_GRID: usize = 6;
const CMD_DG_REFRESH: usize = 7;
const CMD_DG_LAYER_FRONT: usize = 8;
const CMD_DG_LAYER_BACK: usize = 9;
const CMD_DG_WALLPAPER: usize = 10;
const CMD_DG_CUT: usize = 11;
const CMD_DG_COPY: usize = 12;
const CMD_DG_RENAME: usize = 13;
const CMD_DG_CHANGE_ICON: usize = 14;
const CMD_DG_RESET_ICON: usize = 15;
const CMD_DG_REMOVE_FROM_GROUP: usize = 16;
const CMD_DG_DELETE_GROUP: usize = 17;
const CMD_DG_MOVE_DESKTOP: usize = 18;
const CMD_DG_MOVE_NEW_GROUP: usize = 19;
const CMD_DG_MOVE_GROUP_BASE: usize = 100;

#[repr(C)]
struct DropFilesHeader {
    p_files: u32,
    pt_x: i32,
    pt_y: i32,
    f_nc: i32,
    f_wide: i32,
}

fn set_clipboard_files(owner_hwnd: HWND, paths: &[String], cut: bool) -> bool {
    let valid: Vec<&str> = paths
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !s.starts_with("shell:") && !s.starts_with("http"))
        .collect();
    if valid.is_empty() {
        return false;
    }
    let mut wide: Vec<u16> = Vec::new();
    for p in &valid {
        wide.extend(p.encode_utf16());
        wide.push(0);
    }
    wide.push(0);
    let hdr_bytes = std::mem::size_of::<DropFilesHeader>();
    let total_bytes = hdr_bytes + wide.len() * 2;
    let Ok(hmem) = (unsafe { GlobalAlloc(GMEM_MOVEABLE, total_bytes) }) else {
        return false;
    };
    let ptr = unsafe { GlobalLock(hmem) } as *mut u8;
    if ptr.is_null() {
        return false;
    }
    unsafe {
        let hdr = DropFilesHeader {
            p_files: hdr_bytes as u32,
            pt_x: 0,
            pt_y: 0,
            f_nc: 0,
            f_wide: 1,
        };
        std::ptr::copy_nonoverlapping(&hdr as *const DropFilesHeader as *const u8, ptr, hdr_bytes);
        std::ptr::copy_nonoverlapping(
            wide.as_ptr() as *const u8,
            ptr.add(hdr_bytes),
            wide.len() * 2,
        );
        let _ = GlobalUnlock(hmem);
    }
    let opened = unsafe { OpenClipboard(Some(owner_hwnd)) }.is_ok();
    if !opened {
        return false;
    }
    unsafe {
        let _ = EmptyClipboard();
        // CF_HDROP = 15
        let _ = SetClipboardData(15, Some(windows::Win32::Foundation::HANDLE(hmem.0)));
        let fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        if fmt != 0 {
            if let Ok(heff) = GlobalAlloc(GMEM_MOVEABLE, 4) {
                let eptr = GlobalLock(heff) as *mut u32;
                if !eptr.is_null() {
                    // DROPEFFECT_MOVE = 2, DROPEFFECT_COPY = 1
                    *eptr = if cut { 2 } else { 1 };
                    let _ = GlobalUnlock(heff);
                    let _ = SetClipboardData(fmt, Some(windows::Win32::Foundation::HANDLE(heff.0)));
                }
            }
        }
        let _ = CloseClipboard();
    }
    true
}

fn load_groups_list(config_path: &Path) -> Vec<(String, String)> {
    let Ok(cfg) = Config::load(config_path) else {
        return Vec::new();
    };
    cfg.raw_data()
        .pointer("/widgets/desktop_groups/groups")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|g| {
                    let id = g.get("id").and_then(|v| v.as_str())?.to_string();
                    let name = g
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Grupo")
                        .to_string();
                    Some((id, name))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn build_move_submenu(
    config_path: &Path,
    exclude_group_id: Option<&str>,
    include_desktop: bool,
) -> Vec<MenuEntry> {
    let mut sub = Vec::new();
    if include_desktop {
        sub.push(MenuEntry::action(CMD_DG_MOVE_DESKTOP, "Escritorio").with_icon("desktop"));
        sub.push(MenuEntry::separator());
    }
    let groups = load_groups_list(config_path);
    for (gi, (gid, gname)) in groups.iter().enumerate() {
        if exclude_group_id.is_some_and(|ex| ex == gid) {
            continue;
        }
        sub.push(MenuEntry::action(CMD_DG_MOVE_GROUP_BASE + gi, gname).with_icon("folder"));
    }
    if !groups.is_empty() {
        sub.push(MenuEntry::separator());
    }
    sub.push(MenuEntry::action(CMD_DG_MOVE_NEW_GROUP, "Nuevo grupo…").with_icon("add"));
    sub
}

fn append_desktop_options(entries: &mut Vec<MenuEntry>, align_to_grid: bool) {
    if !entries.is_empty() {
        entries.push(MenuEntry::separator());
    }
    entries
        .push(MenuEntry::action(CMD_DG_REFRESH, "Actualizar escritorio\tF5").with_icon("refresh"));
    entries.push(
        MenuEntry::checked(
            CMD_DG_ALIGN_GRID,
            "Alinear iconos a la cuadrícula",
            align_to_grid,
        )
        .with_icon("icons"),
    );
    entries.push(
        MenuEntry::action(CMD_DG_LAYER_FRONT, "Traer iconos al frente de los widgets")
            .with_icon("up"),
    );
    entries.push(
        MenuEntry::action(CMD_DG_LAYER_BACK, "Enviar iconos detrás de los widgets")
            .with_icon("down"),
    );
    entries.push(MenuEntry::separator());
    entries.push(
        MenuEntry::action(CMD_DG_WALLPAPER, "Cambiar fondo de escritorio…").with_icon("picture"),
    );
    entries
        .push(MenuEntry::action(CMD_DG_CONFIG, "Configurar Escritorio +…").with_icon("settings"));
}

fn post_dg_reload(dock_hwnd: HWND) {
    if !dock_hwnd.0.is_null() {
        unsafe {
            let _ = PostMessageW(Some(dock_hwnd), WM_APP_RELOAD_CONFIG, WPARAM(0), LPARAM(0));
        }
    }
}

fn rename_file_or_folder_path(path_str: &str, new_name: &str) -> bool {
    let p = Path::new(path_str);
    let clean = new_name.trim();
    if clean.is_empty() || clean.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return false;
    }
    let Some(parent) = p.parent() else {
        return false;
    };
    let dest = parent.join(clean);
    if dest.exists() {
        return false;
    }
    std::fs::rename(p, dest).is_ok()
}

fn move_target_into_group(
    config_path: &Path,
    source_group_id: Option<&str>,
    target_paths: &[String],
    dest_group_id: &str,
) -> bool {
    Config::mutate_file(config_path, |root| {
        let mut extracted: Vec<serde_json::Value> = Vec::new();
        if let Some(src_gid) = source_group_id {
            if let Some(groups) = root
                .pointer_mut("/widgets/desktop_groups/groups")
                .and_then(|v| v.as_array_mut())
            {
                if let Some(src_g) = groups
                    .iter_mut()
                    .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(src_gid))
                {
                    if let Some(items) = src_g.get_mut("items").and_then(|v| v.as_array_mut()) {
                        let mut kept = Vec::new();
                        for it in items.drain(..) {
                            let t = it
                                .get("target")
                                .or_else(|| it.get("path"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            if target_paths.iter().any(|tp| tp.eq_ignore_ascii_case(t)) {
                                extracted.push(it);
                            } else {
                                kept.push(it);
                            }
                        }
                        *items = kept;
                    }
                }
            }
        } else {
            for tp in target_paths {
                let name = Path::new(tp)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Elemento")
                    .to_string();
                extracted.push(json!({ "name": name, "target": tp, "args": "", "icon_path": "" }));
            }
        }
        if let Some(groups) = root
            .pointer_mut("/widgets/desktop_groups/groups")
            .and_then(|v| v.as_array_mut())
        {
            if let Some(dst_g) = groups
                .iter_mut()
                .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(dest_group_id))
            {
                if !dst_g.get("items").is_some_and(|v| v.is_array()) {
                    dst_g["items"] = json!([]);
                }
                if let Some(items) = dst_g.get_mut("items").and_then(|v| v.as_array_mut()) {
                    items.extend(extracted);
                }
            }
        }
        Ok(())
    })
    .is_ok()
}

fn remove_paths_from_group(config_path: &Path, group_id: &str, target_paths: &[String]) -> bool {
    Config::mutate_file(config_path, |root| {
        if let Some(groups) = root
            .pointer_mut("/widgets/desktop_groups/groups")
            .and_then(|v| v.as_array_mut())
        {
            if let Some(g) = groups
                .iter_mut()
                .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(group_id))
            {
                if let Some(items) = g.get_mut("items").and_then(|v| v.as_array_mut()) {
                    items.retain(|it| {
                        let t = it
                            .get("target")
                            .or_else(|| it.get("path"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        !target_paths.iter().any(|tp| tp.eq_ignore_ascii_case(t))
                    });
                }
            }
        }
        Ok(())
    })
    .is_ok()
}

fn create_new_group_with_paths(
    config_path: &Path,
    name: &str,
    source_group_id: Option<&str>,
    target_paths: &[String],
) -> bool {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(1);
    let new_gid = format!("grp_{ts}");
    if Config::mutate_file(config_path, |root| {
        if !root
            .pointer("/widgets/desktop_groups/groups")
            .is_some_and(|v| v.is_array())
        {
            root["widgets"]["desktop_groups"]["groups"] = json!([]);
        }
        if let Some(groups) = root
            .pointer_mut("/widgets/desktop_groups/groups")
            .and_then(|v| v.as_array_mut())
        {
            groups.push(json!({ "id": new_gid, "name": name.trim(), "items": [] }));
        }
        Ok(())
    })
    .is_ok()
    {
        return move_target_into_group(config_path, source_group_id, target_paths, &new_gid);
    }
    false
}

fn handle_desktop_option_cmd(
    picked: usize,
    config_path: &Path,
    align_to_grid: bool,
    dock_hwnd: HWND,
) -> bool {
    match picked {
        CMD_DG_REFRESH => {
            restore_explorer_desktop_icons();
            post_dg_reload(dock_hwnd);
            true
        }
        CMD_DG_ALIGN_GRID => {
            let next_grid = !align_to_grid;
            if Config::mutate_file(config_path, |root| {
                root["widgets"]["desktop_groups"]["align_to_grid"] = json!(next_grid);
                Ok(())
            })
            .is_ok()
            {
                post_dg_reload(dock_hwnd);
            }
            true
        }
        CMD_DG_LAYER_FRONT | CMD_DG_LAYER_BACK => {
            let layer = if picked == CMD_DG_LAYER_FRONT {
                "front"
            } else {
                "back"
            };
            if Config::mutate_file(config_path, |root| {
                root["widgets"]["desktop_groups"]["icon_layer"] = json!(layer);
                Ok(())
            })
            .is_ok()
            {
                post_dg_reload(dock_hwnd);
            }
            true
        }
        CMD_DG_WALLPAPER => {
            let _ = settings_server::open_settings_ui(
                config_path,
                dock_hwnd.0 as usize,
                None,
                None,
                Some("desktop_wallpaper"),
            );
            true
        }
        CMD_DG_CONFIG => {
            let _ = settings_server::open_settings_ui(
                config_path,
                dock_hwnd.0 as usize,
                None,
                None,
                Some("desktop_groups"),
            );
            true
        }
        _ => false,
    }
}

unsafe extern "system" fn group_card_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DesktopGroupCard;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };
    let mut noop = |_m: &str| {};

    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            st.render(&mut noop);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            st.dragging = true;
            st.moved = false;
            st.drag_start_cursor = pt;
            st.drag_start_win = (st.x, st.y);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !st.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                st.tracking_mouse = true;
            }
            if !st.hovered {
                st.hovered = true;
                st.render(&mut noop);
            }
            if st.dragging {
                let mut pt = POINT::default();
                let _ = unsafe { GetCursorPos(&mut pt) };
                let dx = pt.x - st.drag_start_cursor.x;
                let dy = pt.y - st.drag_start_cursor.y;
                if dx.abs() > 4 || dy.abs() > 4 {
                    st.moved = true;
                }
                if st.moved {
                    st.x = st.drag_start_win.0 + dx;
                    st.y = st.drag_start_win.1 + dy;
                    unsafe {
                        let _ =
                            SetWindowPos(hwnd, None, st.x, st.y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            st.tracking_mouse = false;
            if st.hovered {
                st.hovered = false;
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONUP => {
            if st.dragging {
                st.dragging = false;
                if st.moved {
                    let gid = st.spec.id.clone();
                    let raw_sy = if st.y_offset >= 1500 {
                        st.y - st.y_offset
                    } else {
                        st.y
                    };
                    let (sx, sy) = if st.spec.align_to_grid
                        && st.spec.grid_step_x > 0
                        && st.spec.grid_step_y > 0
                    {
                        let gx = st.spec.grid_origin_x
                            + (((st.x - st.spec.grid_origin_x) as f32)
                                / (st.spec.grid_step_x as f32))
                                .round() as i32
                                * st.spec.grid_step_x;
                        let gy = st.spec.grid_origin_y
                            + (((raw_sy - st.spec.grid_origin_y) as f32)
                                / (st.spec.grid_step_y as f32))
                                .round() as i32
                                * st.spec.grid_step_y;
                        (gx.max(8), gy.max(8))
                    } else {
                        (st.x, raw_sy)
                    };
                    if Config::mutate_file(&st.config_path, |root| {
                        root["widgets"]["desktop_groups"]["positions"][&gid] =
                            json!({ "x": sx, "y": sy });
                        Ok(())
                    })
                    .is_ok()
                        && !st.dock_hwnd.0.is_null()
                    {
                        unsafe {
                            let _ = PostMessageW(
                                Some(st.dock_hwnd),
                                WM_APP_RELOAD_CONFIG,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                } else if !st.dock_hwnd.0.is_null() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(st.dock_hwnd),
                            WM_APP_DESKTOP_GROUP_OPEN_POPUP,
                            WPARAM(st.idx),
                            LPARAM(0),
                        );
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_RBUTTONUP => {
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let primary_target = st
                .spec
                .items
                .first()
                .map(|it| it.target.as_str())
                .unwrap_or("");
            let is_recycle = primary_target.eq_ignore_ascii_case("shell:RecycleBinFolder");
            let is_local_item = !st.spec.is_group
                && !primary_target.is_empty()
                && !primary_target.starts_with("shell:")
                && !primary_target.starts_with("http");
            let all_paths: Vec<String> = st
                .spec
                .items
                .iter()
                .map(|it| it.target.clone())
                .filter(|t| !t.is_empty() && !t.starts_with("shell:") && !t.starts_with("http"))
                .collect();

            let mut entries = Vec::new();
            if is_recycle {
                // Papelera: exclusivamente 3 opciones como Python v2.9.0
                entries.push(MenuEntry::action(CMD_DG_OPEN, "Abrir").with_icon("open"));
                entries.push(
                    MenuEntry::danger(CMD_DG_EMPTY_BIN, "Vaciar Papelera…").with_icon("delete"),
                );
                entries.push(MenuEntry::action(CMD_DG_PROPERTIES, "Propiedades").with_icon("info"));
            } else if st.spec.is_group {
                entries.push(MenuEntry::action(CMD_DG_OPEN, "Abrir grupo").with_icon("folder"));
                if !all_paths.is_empty() {
                    let move_sub = build_move_submenu(&st.config_path, Some(&st.spec.id), true);
                    entries.push(MenuEntry::tiles(vec![
                        MenuTile::command(CMD_DG_CUT, "cut", "Cortar"),
                        MenuTile::command(CMD_DG_COPY, "copy", "Copiar"),
                        MenuTile::submenu("move", "Mover a", move_sub),
                    ]));
                }
                entries.push(MenuEntry::separator());
                entries.push(MenuEntry::action(CMD_DG_RENAME, "Renombrar\tF2").with_icon("rename"));
                entries.push(
                    MenuEntry::yellow(CMD_DG_CHANGE_ICON, "Cambiar icono…").with_icon("picture"),
                );
                entries.push(
                    MenuEntry::red(CMD_DG_RESET_ICON, "Restaurar icono del grupo")
                        .with_icon("undo"),
                );
                entries.push(
                    MenuEntry::danger(CMD_DG_DELETE_GROUP, "Eliminar grupo").with_icon("delete"),
                );
                append_desktop_options(&mut entries, st.spec.align_to_grid);
            } else {
                entries.push(MenuEntry::action(CMD_DG_OPEN, "Abrir").with_icon("open"));
                if is_local_item {
                    entries.push(MenuEntry::separator());
                    let move_sub = build_move_submenu(&st.config_path, None, false);
                    entries.push(MenuEntry::tiles(vec![
                        MenuTile::command(CMD_DG_CUT, "cut", "Cortar"),
                        MenuTile::command(CMD_DG_COPY, "copy", "Copiar"),
                        MenuTile::submenu("move", "Mover a", move_sub),
                    ]));
                    entries.push(MenuEntry::separator());
                    entries.push(
                        MenuEntry::action(CMD_DG_RENAME, "Renombrar\tF2").with_icon("rename"),
                    );
                    entries.push(
                        MenuEntry::yellow(CMD_DG_CHANGE_ICON, "Cambiar icono…")
                            .with_icon("picture"),
                    );
                    entries.push(
                        MenuEntry::red(CMD_DG_RESET_ICON, "Restaurar icono o miniatura")
                            .with_icon("undo"),
                    );
                    entries.push(
                        MenuEntry::action(CMD_DG_SHOW_EXPLORER, "Mostrar en el Explorador")
                            .with_icon("folder"),
                    );
                    entries.push(
                        MenuEntry::action(CMD_DG_PROPERTIES, "Propiedades").with_icon("info"),
                    );
                }
                append_desktop_options(&mut entries, st.spec.align_to_grid);
            }

            let picked =
                unsafe { show_dock_menu(&*st.gfx, hwnd, pt, &entries, st.spec.menu_theme) };
            match picked {
                Some(CMD_DG_OPEN) => {
                    if st.spec.is_group && !st.dock_hwnd.0.is_null() {
                        unsafe {
                            let _ = PostMessageW(
                                Some(st.dock_hwnd),
                                WM_APP_DESKTOP_GROUP_OPEN_POPUP,
                                WPARAM(st.idx),
                                LPARAM(0),
                            );
                        }
                    } else if let Some(it) = st.spec.items.first() {
                        if !it.target.is_empty() {
                            let _ = shell_exec("open", &it.target, &it.args, &it.name, &mut noop);
                        }
                    }
                }
                Some(CMD_DG_EMPTY_BIN) if is_recycle => unsafe {
                    let _ = SHEmptyRecycleBinW(Some(hwnd), PCWSTR::null(), 0);
                },
                Some(CMD_DG_PROPERTIES) if is_recycle => {
                    show_item_properties(hwnd, primary_target);
                }
                Some(CMD_DG_CUT) if !all_paths.is_empty() => {
                    let _ = set_clipboard_files(hwnd, &all_paths, true);
                }
                Some(CMD_DG_COPY) if !all_paths.is_empty() => {
                    let _ = set_clipboard_files(hwnd, &all_paths, false);
                }
                Some(CMD_DG_MOVE_DESKTOP) if st.spec.is_group => {
                    if remove_paths_from_group(&st.config_path, &st.spec.id, &all_paths) {
                        post_dg_reload(st.dock_hwnd);
                    }
                }
                Some(CMD_DG_MOVE_NEW_GROUP) if !all_paths.is_empty() => {
                    if let Some(new_name) = unsafe {
                        prompt_text_modal(
                            &*st.gfx,
                            hwnd,
                            "Nuevo grupo",
                            "Nombre del nuevo grupo:",
                            "Nuevo grupo",
                            st.spec.menu_theme,
                        )
                    } {
                        if !new_name.trim().is_empty()
                            && create_new_group_with_paths(
                                &st.config_path,
                                &new_name,
                                if st.spec.is_group {
                                    Some(&st.spec.id)
                                } else {
                                    None
                                },
                                &all_paths,
                            )
                        {
                            post_dg_reload(st.dock_hwnd);
                        }
                    }
                }
                Some(code) if code >= CMD_DG_MOVE_GROUP_BASE => {
                    let groups = load_groups_list(&st.config_path);
                    if let Some((dst_gid, _)) = groups.get(code - CMD_DG_MOVE_GROUP_BASE) {
                        if move_target_into_group(
                            &st.config_path,
                            if st.spec.is_group {
                                Some(&st.spec.id)
                            } else {
                                None
                            },
                            &all_paths,
                            dst_gid,
                        ) {
                            post_dg_reload(st.dock_hwnd);
                        }
                    }
                }
                Some(CMD_DG_RENAME) => {
                    if let Some(new_name) = unsafe {
                        prompt_text_modal(
                            &*st.gfx,
                            hwnd,
                            "Renombrar",
                            "Nuevo nombre:",
                            &st.spec.name,
                            st.spec.menu_theme,
                        )
                    } {
                        if st.spec.is_group {
                            let gid = st.spec.id.clone();
                            if !new_name.trim().is_empty()
                                && Config::mutate_file(&st.config_path, |root| {
                                    if let Some(groups) = root
                                        .pointer_mut("/widgets/desktop_groups/groups")
                                        .and_then(|v| v.as_array_mut())
                                    {
                                        if let Some(g) = groups.iter_mut().find(|g| {
                                            g.get("id").and_then(|v| v.as_str()) == Some(&gid)
                                        }) {
                                            g["name"] = json!(new_name.trim());
                                        }
                                    }
                                    Ok(())
                                })
                                .is_ok()
                            {
                                post_dg_reload(st.dock_hwnd);
                            }
                        } else if is_local_item
                            && rename_file_or_folder_path(primary_target, &new_name)
                        {
                            post_dg_reload(st.dock_hwnd);
                        }
                    }
                }
                Some(CMD_DG_CHANGE_ICON) => {
                    let _ = settings_server::open_settings_ui(
                        &st.config_path,
                        st.dock_hwnd.0 as usize,
                        None,
                        None,
                        Some("desktop_groups"),
                    );
                }
                Some(CMD_DG_RESET_ICON) => {
                    let gid = st.spec.id.clone();
                    if Config::mutate_file(&st.config_path, |root| {
                        if st.spec.is_group {
                            if let Some(groups) = root
                                .pointer_mut("/widgets/desktop_groups/groups")
                                .and_then(|v| v.as_array_mut())
                            {
                                if let Some(g) = groups
                                    .iter_mut()
                                    .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(&gid))
                                {
                                    if let Some(obj) = g.as_object_mut() {
                                        obj.remove("icon_path");
                                    }
                                }
                            }
                        } else if let Some(map) = root
                            .pointer_mut("/widgets/desktop_groups/custom_icons")
                            .and_then(|v| v.as_object_mut())
                        {
                            map.remove(primary_target);
                        }
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_dg_reload(st.dock_hwnd);
                    }
                }
                Some(CMD_DG_DELETE_GROUP) if st.spec.is_group => {
                    let gid = st.spec.id.clone();
                    if Config::mutate_file(&st.config_path, |root| {
                        if let Some(groups) = root
                            .pointer_mut("/widgets/desktop_groups/groups")
                            .and_then(|v| v.as_array_mut())
                        {
                            groups.retain(|g| g.get("id").and_then(|v| v.as_str()) != Some(&gid));
                        }
                        Ok(())
                    })
                    .is_ok()
                    {
                        post_dg_reload(st.dock_hwnd);
                    }
                }
                Some(CMD_DG_SHOW_EXPLORER) if is_local_item => {
                    open_item_location(primary_target, &mut noop);
                }
                Some(CMD_DG_PROPERTIES) if is_local_item => {
                    show_item_properties(hwnd, primary_target);
                }
                Some(code) => {
                    let _ = handle_desktop_option_cmd(
                        code,
                        &st.config_path,
                        st.spec.align_to_grid,
                        st.dock_hwnd,
                    );
                }
                None => {}
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn group_popup_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut DesktopGroupPopup;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let st = unsafe { &mut *ptr };
    let mut noop = |_m: &str| {};

    match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            st.render(&mut noop);
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if !st.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
                st.tracking_mouse = true;
            }
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let d = st.spec.dpi;
            let cols = st.spec.items.len().clamp(2, 4);
            let cw = ((st.w as f32) - 24.0 * d) / (cols as f32);
            let mut next_hover = None;
            if y >= 44.0 * d {
                let col = ((x - 12.0 * d) / cw).floor() as isize;
                let row = ((y - 44.0 * d) / (76.0 * d)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    if idx < st.spec.items.len() {
                        next_hover = Some(idx);
                    }
                }
            }
            if st.hovered_idx != next_hover {
                st.hovered_idx = next_hover;
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            st.tracking_mouse = false;
            if st.hovered_idx.is_some() {
                st.hovered_idx = None;
                st.render(&mut noop);
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let d = st.spec.dpi;
            let cols = st.spec.items.len().clamp(2, 4);
            let cw = ((st.w as f32) - 24.0 * d) / (cols as f32);
            if y >= 44.0 * d {
                let col = ((x - 12.0 * d) / cw).floor() as isize;
                let row = ((y - 44.0 * d) / (76.0 * d)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    if let Some(it) = st.spec.items.get(idx) {
                        if !it.target.is_empty() {
                            let _ = shell_exec("open", &it.target, &it.args, &it.name, &mut noop);
                        }
                        if !st.dock_hwnd.0.is_null() {
                            unsafe {
                                let _ = PostMessageW(
                                    Some(st.dock_hwnd),
                                    WM_APP_DESKTOP_GROUP_CLOSE_POPUP,
                                    WPARAM(0),
                                    LPARAM(0),
                                );
                            }
                        }
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut pt = POINT::default();
            let _ = unsafe { GetCursorPos(&mut pt) };
            let d = st.spec.dpi;
            let cols = st.spec.items.len().clamp(2, 4);
            let cw = ((st.w as f32) - 24.0 * d) / (cols as f32);
            if y >= 44.0 * d {
                let col = ((x - 12.0 * d) / cw).floor() as isize;
                let row = ((y - 44.0 * d) / (76.0 * d)).floor() as isize;
                if col >= 0 && col < cols as isize && row >= 0 {
                    let idx = (row as usize) * cols + (col as usize);
                    if let Some(it) = st.spec.items.get(idx).cloned() {
                        let is_local = !it.target.is_empty()
                            && !it.target.starts_with("shell:")
                            && !it.target.starts_with("http");
                        let paths = vec![it.target.clone()];
                        let mut entries =
                            vec![MenuEntry::action(CMD_DG_OPEN, "Abrir").with_icon("open")];
                        if is_local {
                            entries.push(MenuEntry::separator());
                            let move_sub =
                                build_move_submenu(&st.spec.config_path, Some(&st.spec.id), true);
                            entries.push(MenuEntry::tiles(vec![
                                MenuTile::command(CMD_DG_CUT, "cut", "Cortar"),
                                MenuTile::command(CMD_DG_COPY, "copy", "Copiar"),
                                MenuTile::submenu("move", "Mover a", move_sub),
                            ]));
                            entries.push(MenuEntry::separator());
                            entries.push(
                                MenuEntry::action(CMD_DG_RENAME, "Renombrar\tF2")
                                    .with_icon("rename"),
                            );
                            entries.push(
                                MenuEntry::yellow(CMD_DG_CHANGE_ICON, "Cambiar icono…")
                                    .with_icon("picture"),
                            );
                            entries.push(
                                MenuEntry::red(CMD_DG_RESET_ICON, "Restaurar icono o miniatura")
                                    .with_icon("undo"),
                            );
                            entries.push(
                                MenuEntry::action(CMD_DG_SHOW_EXPLORER, "Mostrar en el Explorador")
                                    .with_icon("folder"),
                            );
                            entries.push(
                                MenuEntry::action(CMD_DG_PROPERTIES, "Propiedades")
                                    .with_icon("info"),
                            );
                        }
                        entries.push(
                            MenuEntry::danger(CMD_DG_REMOVE_FROM_GROUP, "Sacar del grupo")
                                .with_icon("unpin"),
                        );
                        let picked = unsafe {
                            show_dock_menu(&*st.gfx, hwnd, pt, &entries, st.spec.menu_theme)
                        };
                        match picked {
                            Some(CMD_DG_OPEN) if !it.target.is_empty() => {
                                let _ =
                                    shell_exec("open", &it.target, &it.args, &it.name, &mut noop);
                            }
                            Some(CMD_DG_CUT) if is_local => {
                                let _ = set_clipboard_files(hwnd, &paths, true);
                            }
                            Some(CMD_DG_COPY) if is_local => {
                                let _ = set_clipboard_files(hwnd, &paths, false);
                            }
                            Some(CMD_DG_MOVE_DESKTOP) => {
                                if remove_paths_from_group(
                                    &st.spec.config_path,
                                    &st.spec.id,
                                    &paths,
                                ) {
                                    post_dg_reload(st.dock_hwnd);
                                }
                            }
                            Some(CMD_DG_MOVE_NEW_GROUP) if is_local => {
                                if let Some(new_name) = unsafe {
                                    prompt_text_modal(
                                        &*st.gfx,
                                        hwnd,
                                        "Nuevo grupo",
                                        "Nombre del nuevo grupo:",
                                        "Nuevo grupo",
                                        st.spec.menu_theme,
                                    )
                                } {
                                    if !new_name.trim().is_empty()
                                        && create_new_group_with_paths(
                                            &st.spec.config_path,
                                            &new_name,
                                            Some(&st.spec.id),
                                            &paths,
                                        )
                                    {
                                        post_dg_reload(st.dock_hwnd);
                                    }
                                }
                            }
                            Some(code) if code >= CMD_DG_MOVE_GROUP_BASE => {
                                let groups = load_groups_list(&st.spec.config_path);
                                if let Some((dst_gid, _)) =
                                    groups.get(code - CMD_DG_MOVE_GROUP_BASE)
                                {
                                    if move_target_into_group(
                                        &st.spec.config_path,
                                        Some(&st.spec.id),
                                        &paths,
                                        dst_gid,
                                    ) {
                                        post_dg_reload(st.dock_hwnd);
                                    }
                                }
                            }
                            Some(CMD_DG_RENAME) if is_local => {
                                if let Some(new_name) = unsafe {
                                    prompt_text_modal(
                                        &*st.gfx,
                                        hwnd,
                                        "Renombrar",
                                        "Nuevo nombre:",
                                        &it.name,
                                        st.spec.menu_theme,
                                    )
                                } {
                                    if rename_file_or_folder_path(&it.target, &new_name) {
                                        post_dg_reload(st.dock_hwnd);
                                    }
                                }
                            }
                            Some(CMD_DG_CHANGE_ICON) => {
                                let _ = settings_server::open_settings_ui(
                                    &st.spec.config_path,
                                    st.dock_hwnd.0 as usize,
                                    None,
                                    None,
                                    Some("desktop_groups"),
                                );
                            }
                            Some(CMD_DG_RESET_ICON) => {
                                let target_key = it.target.clone();
                                if Config::mutate_file(&st.spec.config_path, |root| {
                                    if let Some(map) = root
                                        .pointer_mut("/widgets/desktop_groups/custom_icons")
                                        .and_then(|v| v.as_object_mut())
                                    {
                                        map.remove(&target_key);
                                    }
                                    Ok(())
                                })
                                .is_ok()
                                {
                                    post_dg_reload(st.dock_hwnd);
                                }
                            }
                            Some(CMD_DG_REMOVE_FROM_GROUP) => {
                                if remove_paths_from_group(
                                    &st.spec.config_path,
                                    &st.spec.id,
                                    &paths,
                                ) {
                                    post_dg_reload(st.dock_hwnd);
                                }
                            }
                            Some(CMD_DG_SHOW_EXPLORER) if is_local => {
                                open_item_location(&it.target, &mut noop);
                            }
                            Some(CMD_DG_PROPERTIES) if is_local => {
                                show_item_properties(hwnd, &it.target);
                            }
                            _ => {}
                        }
                    }
                }
            }
            windows::Win32::Foundation::LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) == 0
                && !crate::menu::is_menu_active()
                && !st.dock_hwnd.0.is_null()
            {
                unsafe {
                    let _ = PostMessageW(
                        Some(st.dock_hwnd),
                        WM_APP_DESKTOP_GROUP_CLOSE_POPUP,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
