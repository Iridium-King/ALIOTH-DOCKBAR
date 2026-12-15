use crate::effects::set_rgba;
use crate::gfx::GfxContext;
use crate::running_windows::WindowRecord;
use std::ffi::c_void;
use std::time::Instant;
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1HwndRenderTarget, ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmSetWindowAttribute,
    DwmUnregisterThumbnail, DwmUpdateThumbnailProperties, DWMWA_BORDER_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, ValidateRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetCursorPos, GetWindowLongPtrW, IsWindow,
    LoadCursorW, PostMessageW, RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HICON, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE, WM_CLOSE,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const PREVIEW_CLASS: PCWSTR = w!("AliothWinPreviewWnd");
const WM_MOUSELEAVE: u32 = 0x02A3;
pub const TIMER_PREVIEW_HOVER_ID: usize = 6;
pub const TIMER_PREVIEW_WATCH_ID: usize = 7;

#[derive(Clone)]
pub struct PreviewWindowEntry {
    pub hwnd_raw: isize,
    pub title: String,
    pub iconic: bool,
}

pub enum PreviewEvent {
    None,
    Activate(isize),
    CloseTarget,
    LaunchNew,
}

#[derive(Clone)]
struct CardGeom {
    card: D2D_RECT_F,
    close_btn: D2D_RECT_F,
    well: RECT,
    hwnd_raw: isize,
    title: String,
    iconic: bool,
}

struct PreviewInputState {
    mouse_inside: bool,
    tracking_leave: bool,
    cursor_x: f32,
    cursor_y: f32,
    pending_click: Option<(f32, f32)>,
    dirty: bool,
}

pub struct WindowPreviewFlyout {
    pub hwnd: HWND,
    pub owner_item_id: String,
    render_target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    title_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    close_fmt: IDWriteTextFormat,
    cards: Vec<CardGeom>,
    new_btn_rect: Option<D2D_RECT_F>,
    thumbs: Vec<isize>,
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    app_title: String,
    can_launch_new: bool,
    hovered_card: Option<usize>,
    hovered_close: Option<usize>,
    hovered_new_btn: bool,
    input: Box<PreviewInputState>,
    opened_at: Instant,
    esc_was_released: bool,
    mouse_was_released: bool,
    leave_started_at: Option<Instant>,
}

impl Drop for WindowPreviewFlyout {
    fn drop(&mut self) {
        self.unregister_thumbnails();
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl WindowPreviewFlyout {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        gfx: &GfxContext,
        owner_item_id: &str,
        app_title: &str,
        windows: &[&WindowRecord],
        can_launch_new: bool,
        item_screen_rect: RECT,
        dock_pos: &str,
    ) -> Result<Self, String> {
        let entries: Vec<PreviewWindowEntry> = windows
            .iter()
            .take(6)
            .map(|w| PreviewWindowEntry {
                hwnd_raw: w.hwnd_raw,
                title: w.title.clone(),
                iconic: w.iconic,
            })
            .collect();
        if entries.is_empty() {
            return Err("Sin ventanas para previsualizar".to_string());
        }

        register_preview_class()?;

        let single = entries.len() == 1;
        let cols = if entries.len() <= 3 { entries.len() } else { 3 };
        let rows = entries.len().div_ceil(cols);
        let pad_x = 12i32;
        let pad_top = 10i32;
        let pad_bot = 10i32;
        let top_bar_h = 28i32;
        let gap = 10i32;
        let card_w = if single { 236 } else { 206 };
        let card_hdr_h = if single { 0 } else { 24 };
        let card_h = if single { 138 } else { 150 };
        let grid_w = (cols as i32) * card_w + ((cols as i32) - 1) * gap;
        let grid_h = (rows as i32) * card_h + ((rows as i32) - 1) * gap;
        let win_w = 248.max(grid_w + pad_x * 2);
        let win_h = pad_top + top_bar_h + 6 + grid_h + pad_bot;

        let icx = (item_screen_rect.left + item_screen_rect.right) / 2;
        let icy = (item_screen_rect.top + item_screen_rect.bottom) / 2;
        let mon = monitor_rect_at(POINT { x: icx, y: icy });
        let win_gap = 10;

        let (raw_x, raw_y) = match dock_pos {
            "top" => (icx - win_w / 2, item_screen_rect.bottom + win_gap),
            "left" => (item_screen_rect.right + win_gap, icy - win_h / 2),
            "right" => (item_screen_rect.left - win_gap - win_w, icy - win_h / 2),
            _ => (icx - win_w / 2, item_screen_rect.top - win_gap - win_h),
        };
        let win_x = raw_x.clamp(mon.left + 6, (mon.right - win_w - 6).max(mon.left + 6));
        let win_y = raw_y.clamp(mon.top + 6, (mon.bottom - win_h - 6).max(mon.top + 6));

        let mut cards = Vec::with_capacity(entries.len());
        let grid_x0 = (win_w - grid_w) / 2;
        let grid_y0 = pad_top + top_bar_h + 6;
        for (idx, e) in entries.into_iter().enumerate() {
            let r = (idx / cols) as i32;
            let c = (idx % cols) as i32;
            let cx1 = grid_x0 + c * (card_w + gap);
            let cy1 = grid_y0 + r * (card_h + gap);
            let cx2 = cx1 + card_w;
            let cy2 = cy1 + card_h;
            let close_btn = if single {
                let top_cy = pad_top + top_bar_h / 2;
                D2D_RECT_F {
                    left: (win_w - pad_x - 22) as f32,
                    top: (top_cy - 11) as f32,
                    right: (win_w - pad_x) as f32,
                    bottom: (top_cy + 11) as f32,
                }
            } else {
                D2D_RECT_F {
                    left: (cx2 - 24) as f32,
                    top: (cy1 + 2) as f32,
                    right: (cx2 - 2) as f32,
                    bottom: (cy1 + 24) as f32,
                }
            };
            let well = RECT {
                left: cx1 + 6,
                top: if single {
                    cy1 + 6
                } else {
                    cy1 + card_hdr_h + 2
                },
                right: cx2 - 6,
                bottom: cy2 - 6,
            };
            cards.push(CardGeom {
                card: D2D_RECT_F {
                    left: cx1 as f32,
                    top: cy1 as f32,
                    right: cx2 as f32,
                    bottom: cy2 as f32,
                },
                close_btn,
                well,
                hwnd_raw: e.hwnd_raw,
                title: e.title,
                iconic: e.iconic,
            });
        }

        let new_btn_rect = if can_launch_new {
            let right_edge = (win_w - pad_x - if single { 28 } else { 0 }) as f32;
            Some(D2D_RECT_F {
                left: right_edge - 64.0,
                top: (pad_top + 3) as f32,
                right: right_edge,
                bottom: (pad_top + top_bar_h - 3) as f32,
            })
        } else {
            None
        };

        let mut input = Box::new(PreviewInputState {
            mouse_inside: false,
            tracking_leave: false,
            cursor_x: -1.0,
            cursor_y: -1.0,
            pending_click: None,
            dirty: true,
        });

        let hwnd = create_preview_window(win_x, win_y, win_w, win_h, &mut input)?;

        unsafe {
            let corner_pref: i32 = DWMWCP_ROUND.0;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&corner_pref as *const i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&dark as *const i32).cast::<c_void>(),
                std::mem::size_of::<i32>() as u32,
            );
            let border_bgr: u32 = 0x0052_3D30;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border_bgr as *const u32).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: Default::default(),
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: win_w as u32,
                height: win_h as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let render_target = unsafe {
            gfx.d2d_factory_base()
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)
        }
        .map_err(|e| format!("CreateHwndRenderTarget(preview): {e}"))?;

        let brush = unsafe {
            render_target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush(preview): {e}"))?;

        let title_fmt = gfx.create_text_format("Segoe UI", 12.0, true, false)?;
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(ellipsis) = gfx.dwrite_factory.CreateEllipsisTrimmingSign(&title_fmt) {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = title_fmt.SetTrimming(&trim, &ellipsis);
            }
        }
        let btn_fmt = gfx.create_text_format("Segoe UI", 11.0, true, false)?;
        unsafe {
            let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = btn_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        }
        let close_fmt = gfx.create_text_format("Segoe UI", 12.5, true, false)?;
        unsafe {
            let _ = close_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = close_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let mut preview = Self {
            hwnd,
            owner_item_id: owner_item_id.to_string(),
            render_target,
            brush,
            title_fmt,
            btn_fmt,
            close_fmt,
            cards,
            new_btn_rect,
            thumbs: Vec::new(),
            win_x,
            win_y,
            win_w,
            win_h,
            app_title: app_title.to_string(),
            can_launch_new,
            hovered_card: None,
            hovered_close: None,
            hovered_new_btn: false,
            input,
            opened_at: Instant::now(),
            esc_was_released: false,
            mouse_was_released: false,
            leave_started_at: None,
        };

        preview.register_thumbnails();
        preview.render()?;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
        preview.input.dirty = false;
        Ok(preview)
    }

    fn register_thumbnails(&mut self) {
        self.unregister_thumbnails();
        for c in &self.cards {
            let src_hwnd = HWND(c.hwnd_raw as *mut c_void);
            if src_hwnd.0.is_null() || !unsafe { IsWindow(Some(src_hwnd)) }.as_bool() {
                continue;
            }
            let Ok(thumb) = (unsafe { DwmRegisterThumbnail(self.hwnd, src_hwnd) }) else {
                continue;
            };
            let sz_res = unsafe { DwmQueryThumbnailSourceSize(thumb) };
            let well_w = (c.well.right - c.well.left).max(20);
            let well_h = (c.well.bottom - c.well.top).max(20);
            let dst_rect = if let Some(sz) = sz_res.ok().filter(|s| s.cx > 0 && s.cy > 0) {
                let scale = (well_w as f64 / sz.cx as f64).min(well_h as f64 / sz.cy as f64);
                let dw = ((sz.cx as f64) * scale).round().max(16.0) as i32;
                let dh = ((sz.cy as f64) * scale).round().max(16.0) as i32;
                let dx1 = c.well.left + (well_w - dw) / 2;
                let dy1 = c.well.top + (well_h - dh) / 2;
                RECT {
                    left: dx1,
                    top: dy1,
                    right: dx1 + dw,
                    bottom: dy1 + dh,
                }
            } else {
                c.well
            };
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_OPACITY
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: dst_rect,
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
                ..Default::default()
            };
            if unsafe { DwmUpdateThumbnailProperties(thumb, &props) }.is_ok() {
                self.thumbs.push(thumb);
            } else {
                unsafe {
                    let _ = DwmUnregisterThumbnail(thumb);
                }
            }
        }
    }

    fn unregister_thumbnails(&mut self) {
        for th in self.thumbs.drain(..) {
            unsafe {
                let _ = DwmUnregisterThumbnail(th);
            }
        }
    }

    pub fn is_cursor_inside(&self, pt: POINT) -> bool {
        let pad = 6;
        pt.x >= self.win_x - pad
            && pt.x <= self.win_x + self.win_w + pad
            && pt.y >= self.win_y - pad
            && pt.y <= self.win_y + self.win_h + pad
    }

    pub fn should_dismiss(&mut self, over_owner_icon: bool, over_other_dock_icon: bool) -> bool {
        let elapsed = self.opened_at.elapsed().as_secs_f64();
        let esc_down = (unsafe { GetAsyncKeyState(0x1B) } as u16 & 0x8000) != 0;
        if !esc_down {
            self.esc_was_released = true;
        } else if self.esc_was_released && elapsed > 0.12 {
            return true;
        }

        let l_down = (unsafe { GetAsyncKeyState(0x01) } as u16 & 0x8000) != 0;
        let r_down = (unsafe { GetAsyncKeyState(0x02) } as u16 & 0x8000) != 0;
        if !l_down && !r_down {
            self.mouse_was_released = true;
        }

        let mut pt = POINT::default();
        let got_pt = unsafe { GetCursorPos(&mut pt) }.is_ok();
        let over_card = got_pt && self.is_cursor_inside(pt);

        if self.mouse_was_released && (l_down || r_down) && !over_card && !over_owner_icon {
            return true;
        }

        if over_card || over_owner_icon || self.input.mouse_inside {
            self.leave_started_at = None;
            return false;
        }

        if elapsed < 0.25 {
            return false;
        }

        let start = *self.leave_started_at.get_or_insert_with(Instant::now);
        let delay = if over_other_dock_icon { 0.06 } else { 0.26 };
        start.elapsed().as_secs_f64() >= delay
    }

    pub fn poll_and_render(&mut self) -> Result<PreviewEvent, String> {
        if self.input.mouse_inside {
            let lx = self.input.cursor_x;
            let ly = self.input.cursor_y;
            let new_close = self.cards.iter().position(|c| in_rect(c.close_btn, lx, ly));
            let new_card = if new_close.is_none() {
                self.cards.iter().position(|c| in_rect(c.card, lx, ly))
            } else {
                None
            };
            let new_btn = self.new_btn_rect.is_some_and(|r| in_rect(r, lx, ly));
            if new_close != self.hovered_close
                || new_card != self.hovered_card
                || new_btn != self.hovered_new_btn
            {
                self.hovered_close = new_close;
                self.hovered_card = new_card;
                self.hovered_new_btn = new_btn;
                self.input.dirty = true;
            }
        } else if self.hovered_card.is_some()
            || self.hovered_close.is_some()
            || self.hovered_new_btn
        {
            self.hovered_card = None;
            self.hovered_close = None;
            self.hovered_new_btn = false;
            self.input.dirty = true;
        }

        if let Some((cx, cy)) = self.input.pending_click.take() {
            if self.new_btn_rect.is_some_and(|r| in_rect(r, cx, cy)) {
                return Ok(PreviewEvent::LaunchNew);
            }
            if let Some(ci) = self.cards.iter().position(|c| in_rect(c.close_btn, cx, cy)) {
                let hw = self.cards[ci].hwnd_raw;
                let hwnd_t = HWND(hw as *mut c_void);
                if unsafe { IsWindow(Some(hwnd_t)) }.as_bool() {
                    unsafe {
                        let _ = PostMessageW(Some(hwnd_t), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
                return Ok(PreviewEvent::CloseTarget);
            }
            if let Some(ci) = self.cards.iter().position(|c| in_rect(c.card, cx, cy)) {
                return Ok(PreviewEvent::Activate(self.cards[ci].hwnd_raw));
            }
        }

        if self.input.dirty {
            self.input.dirty = false;
            self.render()?;
        }
        Ok(PreviewEvent::None)
    }

    fn render(&self) -> Result<(), String> {
        let ctx: ID2D1DeviceContext = self
            .render_target
            .cast()
            .map_err(|e| format!("cast preview ID2D1DeviceContext: {e}"))?;
        let brush = &self.brush;

        unsafe {
            self.render_target.BeginDraw();
            self.render_target.Clear(Some(&D2D1_COLOR_F {
                r: 21.0 / 255.0,
                g: 25.0 / 255.0,
                b: 35.0 / 255.0,
                a: 1.0,
            }));
        }

        // Borde sutil del contenedor principal
        let outer = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.5,
                top: 0.5,
                right: self.win_w as f32 - 0.5,
                bottom: self.win_h as f32 - 0.5,
            },
            radiusX: 12.0,
            radiusY: 12.0,
        };
        set_rgba(brush, 255, 255, 255, 42);
        unsafe {
            ctx.DrawRoundedRectangle(&outer, brush, 1.0, None);
        }

        // Barra superior: título principal + "+ Nueva"
        let single = self.cards.len() == 1;
        let top_title = if single {
            self.cards[0].title.as_str()
        } else {
            self.app_title.as_str()
        };
        let mut title_right = (self.win_w - 16) as f32;
        if let Some(nb) = self.new_btn_rect {
            title_right = nb.left - 8.0;
        } else if single {
            title_right = self.cards[0].close_btn.left - 6.0;
        }
        let header_r = D2D_RECT_F {
            left: 14.0,
            top: 10.0,
            right: title_right.max(40.0),
            bottom: 38.0,
        };
        set_rgba(brush, 241, 245, 249, 250);
        let h_u16: Vec<u16> = top_title.encode_utf16().collect();
        unsafe {
            ctx.DrawText(
                &h_u16,
                &self.title_fmt,
                &header_r,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        if let Some(nb) = self.new_btn_rect {
            if self.can_launch_new {
                let nb_rr = D2D1_ROUNDED_RECT {
                    rect: nb,
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                if self.hovered_new_btn {
                    set_rgba(brush, 59, 130, 246, 175);
                } else {
                    set_rgba(brush, 38, 49, 72, 220);
                }
                unsafe {
                    ctx.FillRoundedRectangle(&nb_rr, brush);
                }
                set_rgba(brush, 147, 197, 253, 140);
                unsafe {
                    ctx.DrawRoundedRectangle(&nb_rr, brush, 1.0, None);
                }
                let nt: Vec<u16> = "+ Nueva".encode_utf16().collect();
                set_rgba(brush, 241, 245, 249, 250);
                unsafe {
                    ctx.DrawText(
                        &nt,
                        &self.btn_fmt,
                        &nb,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }

        for (idx, c) in self.cards.iter().enumerate() {
            let card_rr = D2D1_ROUNDED_RECT {
                rect: c.card,
                radiusX: 10.0,
                radiusY: 10.0,
            };
            let is_hov = self.hovered_card == Some(idx);
            if is_hov {
                set_rgba(brush, 33, 41, 58, 255);
            } else {
                set_rgba(brush, 26, 31, 44, 255);
            }
            unsafe {
                ctx.FillRoundedRectangle(&card_rr, brush);
            }
            if is_hov {
                set_rgba(brush, 96, 165, 250, 210);
            } else {
                set_rgba(brush, 255, 255, 255, 34);
            }
            unsafe {
                ctx.DrawRoundedRectangle(&card_rr, brush, if is_hov { 1.5 } else { 1.0 }, None);
            }

            // Encabezado de tarjeta múltiple
            if !single {
                let hdr_r = D2D_RECT_F {
                    left: c.card.left + 8.0,
                    top: c.card.top + 3.0,
                    right: c.close_btn.left - 4.0,
                    bottom: c.card.top + 25.0,
                };
                set_rgba(brush, 226, 232, 240, 240);
                let cu16: Vec<u16> = c.title.encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &cu16,
                        &self.title_fmt,
                        &hdr_r,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Etiqueta discreta si la ventana está minimizada
            if c.iconic {
                let min_r = D2D_RECT_F {
                    left: c.well.left as f32 + 4.0,
                    top: c.well.top as f32 + 4.0,
                    right: c.well.right as f32 - 4.0,
                    bottom: c.well.bottom as f32 - 4.0,
                };
                set_rgba(brush, 148, 163, 184, 175);
                let min_txt: Vec<u16> = "Minimizada • clic para restaurar".encode_utf16().collect();
                unsafe {
                    ctx.DrawText(
                        &min_txt,
                        &self.btn_fmt,
                        &min_r,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Botón cerrar ×
            let close_rr = D2D1_ROUNDED_RECT {
                rect: c.close_btn,
                radiusX: 6.0,
                radiusY: 6.0,
            };
            let close_hov = self.hovered_close == Some(idx);
            if close_hov {
                set_rgba(brush, 239, 68, 68, 220);
                unsafe {
                    ctx.FillRoundedRectangle(&close_rr, brush);
                }
            } else {
                set_rgba(brush, 255, 255, 255, 24);
                unsafe {
                    ctx.FillRoundedRectangle(&close_rr, brush);
                }
            }
            set_rgba(brush, 255, 255, 255, if close_hov { 255 } else { 205 });
            let x_glyph: Vec<u16> = "×".encode_utf16().collect();
            unsafe {
                ctx.DrawText(
                    &x_glyph,
                    &self.close_fmt,
                    &c.close_btn,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let _ = unsafe { self.render_target.EndDraw(None, None) };
        Ok(())
    }
}

fn in_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn monitor_rect_at(pt: POINT) -> RECT {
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

fn register_preview_class() -> Result<(), String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.ok();
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(preview_wnd_proc),
        hInstance: hinst.into(),
        hIcon: HICON::default(),
        hCursor: cursor.unwrap_or_default(),
        lpszClassName: PREVIEW_CLASS,
        ..Default::default()
    };
    unsafe {
        RegisterClassExW(&wc);
    }
    Ok(())
}

fn create_preview_window(
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    input: &mut PreviewInputState,
) -> Result<HWND, String> {
    let hinst = unsafe { GetModuleHandleW(None) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let ptr = (input as *mut PreviewInputState) as *const c_void;
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            PREVIEW_CLASS,
            PCWSTR::null(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            Some(ptr),
        )
    }
    .map_err(|e| format!("CreateWindowExW(preview): {e}"))
}

unsafe extern "system" fn preview_wnd_proc(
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
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut PreviewInputState;
    if !ptr.is_null() {
        let st = &mut *ptr;
        match msg {
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                st.dirty = true;
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                st.mouse_inside = true;
                st.cursor_x = x;
                st.cursor_y = y;
                st.dirty = true;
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
            WM_LBUTTONUP => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                st.pending_click = Some((x, y));
                return LRESULT(0);
            }
            _ => {}
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}
