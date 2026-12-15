use std::ffi::c_void;
use std::time::{Duration, Instant};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DeregisterShellHookWindow, DestroyWindow, FindWindowExW,
    GetClassNameW, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetTopWindow, GetWindow,
    GetWindowLongPtrW, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, KillTimer, PostMessageW,
    RegisterClassExW, RegisterShellHookWindow, RegisterWindowMessageW, SetLayeredWindowAttributes,
    SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, CREATESTRUCTW, GWLP_USERDATA,
    GWL_EXSTYLE, GW_HWNDNEXT, HSHELL_WINDOWACTIVATED, HWND_NOTOPMOST, HWND_TOPMOST, LWA_ALPHA,
    SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE,
    SW_SHOWNOACTIVATE, WM_APP, WM_MOUSEMOVE, WM_NCCREATE, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

pub const WM_APP_EDGE_TRIGGER: u32 = WM_APP + 5;
pub const TIMER_AUTOHIDE_WATCH_ID: usize = 2;

const IGNORE_APP_CLASSES: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "TaskListThumbnailWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Xaml_WindowedPopupClass",
    "EdgeUiInputTopWndClass",
    "MultitaskingViewFrame",
    "ForegroundStaging",
];

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn is_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: i32 = 0;
    let res = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut i32).cast::<c_void>(),
            std::mem::size_of::<i32>() as u32,
        )
    };
    res.is_ok() && cloaked != 0
}

pub fn is_shell_class(cls: &str) -> bool {
    matches!(
        cls,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    )
}

/// Recorre el Z-order de arriba a abajo (`GetTopWindow -> GW_HWNDNEXT`) tal como `window_utils.py`.
/// Devuelve `(lowest_normal_app_above_desktop, desktop_cover_hwnd)`.
pub fn find_lowest_app_above_desktop(exclude: &[HWND]) -> (Option<HWND>, Option<HWND>) {
    let sw = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(800);
    let sh = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(600);

    let mut lowest_app: Option<HWND> = None;
    let mut desk_cover: Option<HWND> = None;

    let mut cur = unsafe { GetTopWindow(None) }.ok();
    let mut steps = 0usize;

    while let Some(h) = cur {
        if steps >= 700 {
            break;
        }
        steps += 1;
        let nxt = unsafe { GetWindow(h, GW_HWNDNEXT) }.ok();

        if exclude.contains(&h)
            || !unsafe { IsWindowVisible(h) }.as_bool()
            || unsafe { IsIconic(h) }.as_bool()
        {
            cur = nxt;
            continue;
        }

        let cls = window_class_name(h);
        if cls == "Progman" || cls == "WorkerW" {
            if !is_cloaked(h) {
                let has_defview =
                    unsafe { FindWindowExW(Some(h), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }
                        .is_ok();
                let mut rect = RECT::default();
                let is_fullscreen =
                    if !has_defview && unsafe { GetWindowRect(h, &mut rect) }.is_ok() {
                        (rect.right - rect.left) >= (sw * 3 / 4)
                            && (rect.bottom - rect.top) >= (sh * 3 / 4)
                    } else {
                        false
                    };
                if has_defview || is_fullscreen {
                    desk_cover = Some(h);
                    break;
                }
            }
            cur = nxt;
            continue;
        }

        let ex = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32;
        if (ex & WS_EX_TOOLWINDOW.0) != 0 || (ex & WS_EX_TOPMOST.0) != 0 {
            cur = nxt;
            continue;
        }
        if IGNORE_APP_CLASSES.iter().any(|c| *c == cls) {
            cur = nxt;
            continue;
        }
        if unsafe { GetWindowTextLengthW(h) } <= 0 {
            cur = nxt;
            continue;
        }
        if is_cloaked(h) {
            cur = nxt;
            continue;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(h, &mut rect) }.is_err() {
            cur = nxt;
            continue;
        }
        if (rect.right - rect.left) <= 40 || (rect.bottom - rect.top) <= 40 {
            cur = nxt;
            continue;
        }

        lowest_app = Some(h);
        cur = nxt;
    }

    (lowest_app, desk_cover)
}

/// Coloca `dock_hwnd` por debajo de cualquier ventana de app visible (y encima del escritorio/`WorkerW`),
/// o como `HWND_TOPMOST` cuando no hay apps sobre el escritorio (`Win+D` / escritorio limpio).
/// Devuelve `true` si hay apps visibles por encima de la dockbar.
pub fn place_above_desktop_below_apps(dock_hwnd: HWND, exclude: &[HWND]) -> bool {
    if !unsafe { IsWindow(Some(dock_hwnd)) }.as_bool() {
        return false;
    }
    let (lowest_app, _desk) = find_lowest_app_above_desktop(exclude);
    if let Some(anchor) = lowest_app {
        unsafe {
            let _ = SetWindowPos(
                dock_hwnd,
                Some(HWND_NOTOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = SetWindowPos(
                dock_hwnd,
                Some(anchor),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        true
    } else {
        unsafe {
            let _ = SetWindowPos(
                dock_hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        false
    }
}

pub fn set_dock_topmost(dock_hwnd: HWND) {
    unsafe {
        let _ = SetWindowPos(
            dock_hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

pub struct AutohideController {
    dock_hwnd: HWND,
    edge_hwnd: Option<HWND>,
    shell_hook_msg: u32,
    shell_hook_registered: bool,
    pub enabled: bool,
    pub is_revealed: bool,
    pub has_apps_above: bool,
    pub last_leave_at: Instant,
    watch_timer_armed: bool,
    prev_btn_down: bool,
    last_edge_rect: (i32, i32, i32, i32),
    edge_visible: bool,
}

impl AutohideController {
    pub fn new(dock_hwnd: HWND, autohide: bool, y_offset: i32) -> Self {
        let active = autohide && y_offset == 0;
        let shell_hook_msg = unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) };
        let shell_hook_registered = unsafe { RegisterShellHookWindow(dock_hwnd) }.as_bool();
        let edge_hwnd = create_edge_sensor_window(dock_hwnd).ok();

        Self {
            dock_hwnd,
            edge_hwnd,
            shell_hook_msg,
            shell_hook_registered,
            enabled: active,
            is_revealed: true,
            has_apps_above: false,
            last_leave_at: Instant::now(),
            watch_timer_armed: false,
            prev_btn_down: false,
            last_edge_rect: (0, 0, 0, 0),
            edge_visible: false,
        }
    }

    pub fn shell_hook_msg(&self) -> u32 {
        self.shell_hook_msg
    }

    pub fn update_policy(
        &mut self,
        autohide: bool,
        y_offset: i32,
        mon_rect: RECT,
        position: &str,
        trigger_thickness: i32,
        pill_screen_rect: RECT,
    ) {
        self.enabled = autohide && y_offset == 0;
        if !self.enabled {
            self.is_revealed = true;
            set_dock_topmost(self.dock_hwnd);
            self.disarm_watch_timer();
            self.hide_edge_sensor();
            return;
        }
        self.update_edge_geometry(mon_rect, position, trigger_thickness, pill_screen_rect);
        if !self.is_revealed {
            self.sync_tucked_zorder();
        } else {
            self.hide_edge_sensor();
        }
    }

    pub fn reveal(&mut self) {
        if !self.is_revealed {
            self.is_revealed = true;
        }
        self.last_leave_at = Instant::now();
        set_dock_topmost(self.dock_hwnd);
        self.hide_edge_sensor();
    }

    pub fn tuck(&mut self) {
        if !self.enabled {
            return;
        }
        self.is_revealed = false;
        self.disarm_watch_timer();
        self.sync_tucked_zorder();
    }

    pub fn sync_tucked_zorder(&mut self) {
        if !self.enabled {
            self.hide_edge_sensor();
            return;
        }
        let mut excl = vec![self.dock_hwnd];
        if let Some(eh) = self.edge_hwnd {
            excl.push(eh);
        }
        self.has_apps_above = place_above_desktop_below_apps(self.dock_hwnd, &excl);
        if !self.is_revealed && self.has_apps_above {
            self.show_edge_sensor();
        } else {
            self.hide_edge_sensor();
        }
    }

    pub fn on_dock_mouse_enter(&mut self) {
        self.reveal();
        self.disarm_watch_timer();
    }

    pub fn on_dock_mouse_leave(&mut self, flyout_open: bool, menu_open: bool, effect_active: bool) {
        self.last_leave_at = Instant::now();
        if self.enabled && self.is_revealed && !flyout_open && !menu_open {
            self.arm_watch_timer();
        } else if !self.enabled && effect_active {
            self.disarm_watch_timer();
        }
    }

    pub fn sync_watch_timer(&mut self, mouse_inside: bool, flyout_open: bool, menu_open: bool) {
        if self.enabled && self.is_revealed && !mouse_inside && !flyout_open && !menu_open {
            self.arm_watch_timer();
        } else {
            self.disarm_watch_timer();
        }
    }

    /// Devuelve `true` si el dock debe ocultarse ahora detrás de las ventanas abiertas.
    pub fn on_watch_tick(
        &mut self,
        delay_secs: f64,
        mouse_inside: bool,
        flyout_open: bool,
        menu_open: bool,
        effect_active: bool,
    ) -> bool {
        if !self.enabled || !self.is_revealed || mouse_inside || flyout_open || menu_open {
            self.disarm_watch_timer();
            self.prev_btn_down = false;
            return false;
        }

        let st_l = unsafe { GetAsyncKeyState(0x01) };
        let st_r = unsafe { GetAsyncKeyState(0x02) };
        let btn_down = ((st_l | st_r) & -0x8000i16) != 0;
        let btn_just_pressed = (((st_l | st_r) & 1) != 0) || (btn_down && !self.prev_btn_down);
        self.prev_btn_down = btn_down;

        if btn_just_pressed && !self.cursor_at_edge_strip() {
            return true;
        }

        if !btn_down
            && !effect_active
            && self.last_leave_at.elapsed() >= Duration::from_secs_f64(delay_secs.clamp(0.1, 10.0))
        {
            return true;
        }

        false
    }

    pub fn handle_shell_hook(
        &mut self,
        wparam: usize,
        mouse_inside: bool,
        flyout_hwnd: Option<HWND>,
        menu_open: bool,
        effect_active: bool,
    ) {
        let code = (wparam & 0x7FFF) as u32;
        if code != HSHELL_WINDOWACTIVATED && code != 1 && code != 2 {
            // HSHELL_WINDOWACTIVATED (4), HSHELL_WINDOWCREATED (1), HSHELL_WINDOWDESTROYED (2)
            return;
        }

        if !self.enabled {
            return;
        }

        if !self.is_revealed {
            self.sync_tucked_zorder();
            return;
        }

        if code == HSHELL_WINDOWACTIVATED
            && !mouse_inside
            && flyout_hwnd.is_none()
            && !menu_open
            && !effect_active
        {
            let fg = unsafe { GetForegroundWindow() };
            if !fg.is_invalid() && fg != self.dock_hwnd {
                let mut pid = 0u32;
                unsafe {
                    GetWindowThreadProcessId(fg, Some(&mut pid));
                }
                if pid != std::process::id() {
                    let cls = window_class_name(fg);
                    if !is_shell_class(&cls) {
                        self.tuck();
                    } else {
                        set_dock_topmost(self.dock_hwnd);
                    }
                }
            }
        }
    }

    pub fn update_edge_geometry(
        &mut self,
        mon_rect: RECT,
        position: &str,
        trigger_thickness: i32,
        pill_screen_rect: RECT,
    ) {
        let Some(eh) = self.edge_hwnd else {
            return;
        };
        let thick = (trigger_thickness + 2).clamp(2, 16);
        let mon_w = (mon_rect.right - mon_rect.left).max(200);
        let mon_h = (mon_rect.bottom - mon_rect.top).max(200);

        let (x, y, w, h) = match position {
            "top" => {
                let sx1 = (pill_screen_rect.left - 24).clamp(mon_rect.left, mon_rect.right - 64);
                let sx2 = (pill_screen_rect.right + 24).clamp(sx1 + 64, mon_rect.right);
                (sx1, mon_rect.top, (sx2 - sx1).max(64), thick)
            }
            "left" => {
                let sy1 = (pill_screen_rect.top - 24).clamp(mon_rect.top, mon_rect.bottom - 64);
                let sy2 = (pill_screen_rect.bottom + 24).clamp(sy1 + 64, mon_rect.bottom);
                (mon_rect.left, sy1, thick, (sy2 - sy1).min(mon_h).max(64))
            }
            "right" => {
                let sy1 = (pill_screen_rect.top - 24).clamp(mon_rect.top, mon_rect.bottom - 64);
                let sy2 = (pill_screen_rect.bottom + 24).clamp(sy1 + 64, mon_rect.bottom);
                (
                    mon_rect.right - thick,
                    sy1,
                    thick,
                    (sy2 - sy1).min(mon_h).max(64),
                )
            }
            _ => {
                // Evita la esquina inferior derecha de Mostrar escritorio en Windows 11.
                let safe_right = (mon_rect.right - 20).max(mon_rect.left + 80);
                let sx1 = (pill_screen_rect.left - 24)
                    .clamp(mon_rect.left, (safe_right - 64).max(mon_rect.left));
                let sx2 = (pill_screen_rect.right + 24).clamp(sx1 + 64, safe_right);
                let bw = (sx2 - sx1).min(mon_w).max(64);
                (sx1, mon_rect.bottom - thick, bw, thick)
            }
        };

        if (x, y, w, h) != self.last_edge_rect {
            self.last_edge_rect = (x, y, w, h);
            unsafe {
                let _ = SetWindowPos(eh, None, x, y, w, h, SWP_NOACTIVATE);
            }
        }
    }

    fn cursor_at_edge_strip(&self) -> bool {
        let Some(eh) = self.edge_hwnd else {
            return false;
        };
        let mut pt = POINT::default();
        let mut r = RECT::default();
        if unsafe { GetCursorPos(&mut pt) }.is_ok() && unsafe { GetWindowRect(eh, &mut r) }.is_ok()
        {
            pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
        } else {
            false
        }
    }

    fn show_edge_sensor(&mut self) {
        let Some(eh) = self.edge_hwnd else {
            return;
        };
        if !self.edge_visible {
            self.edge_visible = true;
            unsafe {
                let _ = ShowWindow(eh, SW_SHOWNOACTIVATE);
            }
        }
        unsafe {
            let _ = SetWindowPos(
                eh,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn hide_edge_sensor(&mut self) {
        if let Some(eh) = self.edge_hwnd {
            if self.edge_visible {
                self.edge_visible = false;
                unsafe {
                    let _ = ShowWindow(eh, SW_HIDE);
                }
            }
        }
    }

    fn arm_watch_timer(&mut self) {
        if !self.watch_timer_armed {
            self.watch_timer_armed = true;
            unsafe {
                let _ = SetTimer(Some(self.dock_hwnd), TIMER_AUTOHIDE_WATCH_ID, 60, None);
            }
        }
    }

    pub fn disarm_watch_timer(&mut self) {
        if self.watch_timer_armed {
            self.watch_timer_armed = false;
            unsafe {
                let _ = KillTimer(Some(self.dock_hwnd), TIMER_AUTOHIDE_WATCH_ID);
            }
        }
    }
}

impl Drop for AutohideController {
    fn drop(&mut self) {
        self.disarm_watch_timer();
        if self.shell_hook_registered {
            unsafe {
                let _ = DeregisterShellHookWindow(self.dock_hwnd);
            }
        }
        if let Some(eh) = self.edge_hwnd.take() {
            unsafe {
                let _ = DestroyWindow(eh);
            }
        }
    }
}

fn create_edge_sensor_window(dock_hwnd: HWND) -> Result<HWND, String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let class_name = w!("AliothDockEdgeSensorWnd");
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(edge_wnd_proc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = HSTRING::from("Alioth Edge Sensor");
    let dock_ptr = dock_hwnd.0 as isize;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            class_name,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            64,
            4,
            None,
            None,
            Some(hinst.into()),
            Some(dock_ptr as *const c_void),
        )
    }
    .map_err(|e| format!("CreateWindowExW(edge): {e}"))?;

    unsafe {
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 1, LWA_ALPHA);
    }
    Ok(hwnd)
}

unsafe extern "system" fn edge_wnd_proc(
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
    if msg == WM_MOUSEMOVE {
        let dock_raw = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut c_void;
        if !dock_raw.is_null() {
            let dock_hwnd = HWND(dock_raw);
            let _ = PostMessageW(Some(dock_hwnd), WM_APP_EDGE_TRIGGER, WPARAM(0), LPARAM(0));
        }
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
