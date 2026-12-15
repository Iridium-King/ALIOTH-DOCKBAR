use std::ffi::c_void;
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1,
    ID2D1PathGeometry, ID2D1StrokeStyle, D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_NONE,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE,
    D2D1_DASH_STYLE_DASH, D2D1_DASH_STYLE_DOT, D2D1_DASH_STYLE_SOLID,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_LINE_JOIN_ROUND,
    D2D1_QUADRATIC_BEZIER_SEGMENT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_UNIT_MODE_PIXELS,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows_numerics::Vector2;

pub struct GfxContext {
    _d3d_device: ID3D11Device,
    pub swap_chain: IDXGISwapChain1,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    pub d2d_ctx: ID2D1DeviceContext,
    pub dwrite_factory: IDWriteFactory,
    _dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
}

pub struct WindowSurface {
    pub swap_chain: IDXGISwapChain1,
    pub d2d_ctx: ID2D1DeviceContext,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
}

impl WindowSurface {
    pub fn begin_draw(&self) {
        unsafe {
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
    }

    pub fn end_draw_and_present(&self) -> Result<bool, String> {
        present_surface(&self.d2d_ctx, &self.swap_chain)
    }
}

fn present_surface(
    d2d_ctx: &ID2D1DeviceContext,
    swap_chain: &IDXGISwapChain1,
) -> Result<bool, String> {
    let end_res = unsafe { d2d_ctx.EndDraw(None, None) };
    if let Err(e) = end_res {
        if e.code() == D2DERR_RECREATE_TARGET {
            return Ok(false);
        }
        return Err(format!("EndDraw falló: {e}"));
    }

    let present_hr = unsafe { swap_chain.Present(1, DXGI_PRESENT(0)) };
    if present_hr.is_err() {
        if present_hr == DXGI_ERROR_DEVICE_REMOVED || present_hr == DXGI_ERROR_DEVICE_RESET {
            return Ok(false);
        }
        return Err(format!("Present falló: {}", present_hr.message()));
    }
    Ok(true)
}

impl GfxContext {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);

        let d3d_device = create_d3d11_device()?;
        let dxgi_device: IDXGIDevice = d3d_device
            .cast()
            .map_err(|e| format!("cast IDXGIDevice: {e}"))?;
        let adapter =
            unsafe { dxgi_device.GetAdapter() }.map_err(|e| format!("GetAdapter: {e}"))?;
        let dxgi_factory: IDXGIFactory2 =
            unsafe { adapter.GetParent() }.map_err(|e| format!("GetParent IDXGIFactory2: {e}"))?;

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };

        let swap_chain =
            unsafe { dxgi_factory.CreateSwapChainForComposition(&d3d_device, &sc_desc, None) }
                .map_err(|e| format!("CreateSwapChainForComposition: {e}"))?;

        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| format!("D2D1CreateFactory: {e}"))?;

        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device) }
            .map_err(|e| format!("D2D CreateDevice: {e}"))?;

        let d2d_ctx = unsafe { d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE) }
            .map_err(|e| format!("CreateDeviceContext: {e}"))?;

        unsafe {
            d2d_ctx.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
        }

        bind_back_buffer(&swap_chain, &d2d_ctx)?;

        let dcomp_device: IDCompositionDevice =
            unsafe { DCompositionCreateDevice(&dxgi_device) }
                .map_err(|e| format!("DCompositionCreateDevice: {e}"))?;

        let dcomp_target = unsafe { dcomp_device.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| format!("CreateTargetForHwnd: {e}"))?;

        let dcomp_visual =
            unsafe { dcomp_device.CreateVisual() }.map_err(|e| format!("CreateVisual: {e}"))?;

        unsafe {
            dcomp_visual
                .SetContent(&swap_chain)
                .map_err(|e| format!("Visual::SetContent: {e}"))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| format!("Target::SetRoot: {e}"))?;
            dcomp_device
                .Commit()
                .map_err(|e| format!("DComposition Commit: {e}"))?;
        }

        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .map_err(|e| format!("DWriteCreateFactory: {e}"))?;

        Ok(Self {
            _d3d_device: d3d_device,
            swap_chain,
            _d2d_factory: d2d_factory,
            _d2d_device: d2d_device,
            d2d_ctx,
            dwrite_factory,
            _dcomp_device: dcomp_device,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
        })
    }

    pub fn begin_draw(&self) {
        unsafe {
            self.d2d_ctx.BeginDraw();
            self.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
        }
    }

    /// Finaliza el frame y presenta con VSync (`Present(1, 0)`).
    /// Devuelve `Ok(false)` si el dispositivo fue perdido y requiere recreación.
    pub fn end_draw_and_present(&self) -> Result<bool, String> {
        present_surface(&self.d2d_ctx, &self.swap_chain)
    }

    /// Redimensiona la swap chain cuando cambia la posición (`bottom`/`top`/`left`/`right`) o escala.
    pub fn resize(&mut self, width: u32, height: u32) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        unsafe {
            self.d2d_ctx.SetTarget(None);
            self.swap_chain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| format!("ResizeBuffers: {e}"))?;
        }
        bind_back_buffer(&self.swap_chain, &self.d2d_ctx)?;
        unsafe {
            self._dcomp_device
                .Commit()
                .map_err(|e| format!("DComposition Commit(resize): {e}"))?;
        }
        Ok(())
    }

    /// Crea una superficie DirectComposition secundaria compartiendo el mismo dispositivo D3D11/D2D1.
    /// Permite dibujar bitmaps existentes del dockbar sin recrear otro contexto de GPU.
    pub fn create_window_surface(
        &self,
        hwnd: HWND,
        width: u32,
        height: u32,
    ) -> Result<WindowSurface, String> {
        let width = width.max(1);
        let height = height.max(1);

        let dxgi_device: IDXGIDevice = self
            ._d3d_device
            .cast()
            .map_err(|e| format!("cast IDXGIDevice: {e}"))?;
        let adapter =
            unsafe { dxgi_device.GetAdapter() }.map_err(|e| format!("GetAdapter: {e}"))?;
        let dxgi_factory: IDXGIFactory2 =
            unsafe { adapter.GetParent() }.map_err(|e| format!("GetParent IDXGIFactory2: {e}"))?;

        let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width,
            Height: height,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };

        let swap_chain = unsafe {
            dxgi_factory.CreateSwapChainForComposition(&self._d3d_device, &sc_desc, None)
        }
        .map_err(|e| format!("CreateSwapChainForComposition(flyout): {e}"))?;

        let d2d_ctx = unsafe {
            self._d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
        }
        .map_err(|e| format!("CreateDeviceContext(flyout): {e}"))?;
        unsafe {
            d2d_ctx.SetUnitMode(D2D1_UNIT_MODE_PIXELS);
        }
        bind_back_buffer(&swap_chain, &d2d_ctx)?;

        let dcomp_target = unsafe { self._dcomp_device.CreateTargetForHwnd(hwnd, true) }
            .map_err(|e| format!("CreateTargetForHwnd(flyout): {e}"))?;
        let dcomp_visual = unsafe { self._dcomp_device.CreateVisual() }
            .map_err(|e| format!("CreateVisual(flyout): {e}"))?;
        unsafe {
            dcomp_visual
                .SetContent(&swap_chain)
                .map_err(|e| format!("Visual::SetContent(flyout): {e}"))?;
            dcomp_target
                .SetRoot(&dcomp_visual)
                .map_err(|e| format!("Target::SetRoot(flyout): {e}"))?;
            self._dcomp_device
                .Commit()
                .map_err(|e| format!("DComposition Commit(flyout): {e}"))?;
        }

        Ok(WindowSurface {
            swap_chain,
            d2d_ctx,
            _dcomp_target: dcomp_target,
            _dcomp_visual: dcomp_visual,
        })
    }

    pub fn resize_surface(
        &self,
        surface: &WindowSurface,
        width: u32,
        height: u32,
    ) -> Result<(), String> {
        let w = width.max(1);
        let h = height.max(1);
        unsafe {
            surface.d2d_ctx.SetTarget(None);
            surface
                .swap_chain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| format!("ResizeBuffers(surface): {e}"))?;
        }
        bind_back_buffer(&surface.swap_chain, &surface.d2d_ctx)?;
        unsafe {
            self._dcomp_device
                .Commit()
                .map_err(|e| format!("DComposition Commit(resize_surface): {e}"))?;
        }
        Ok(())
    }

    pub fn d2d_factory_base(&self) -> &ID2D1Factory {
        &self._d2d_factory
    }

    pub fn create_round_stroke_style(&self) -> Result<ID2D1StrokeStyle, String> {
        self.create_stroke_style_with_dash(D2D1_DASH_STYLE_SOLID)
    }

    pub fn create_dashed_stroke_style(&self, style: &str) -> Result<ID2D1StrokeStyle, String> {
        let dash = match style.trim().to_ascii_lowercase().as_str() {
            "dashed" => D2D1_DASH_STYLE_DASH,
            "dotted" => D2D1_DASH_STYLE_DOT,
            _ => D2D1_DASH_STYLE_SOLID,
        };
        self.create_stroke_style_with_dash(dash)
    }

    fn create_stroke_style_with_dash(
        &self,
        dash_style: D2D1_DASH_STYLE,
    ) -> Result<ID2D1StrokeStyle, String> {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 2.0,
            dashStyle: dash_style,
            dashOffset: 0.0,
        };
        let base_factory: &ID2D1Factory = &self._d2d_factory;
        unsafe { base_factory.CreateStrokeStyle(&props, None) }
            .map_err(|e| format!("CreateStrokeStyle: {e}"))
    }

    pub fn create_path_geometry(&self) -> Result<ID2D1PathGeometry, String> {
        let base_factory: &ID2D1Factory = &self._d2d_factory;
        unsafe { base_factory.CreatePathGeometry() }.map_err(|e| format!("CreatePathGeometry: {e}"))
    }

    /// Crea un trapecio con esquinas redondeadas para `dock_bg_tilt` (perspectiva 3D).
    #[allow(clippy::too_many_arguments)]
    pub fn create_rounded_trapezoid_geometry(
        &self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        top_inset: f32,
        bottom_inset: f32,
        radius: f32,
    ) -> Result<ID2D1PathGeometry, String> {
        let geom = self.create_path_geometry()?;
        let corners = [
            Vector2 {
                x: x1 + top_inset,
                y: y1,
            },
            Vector2 {
                x: x2 - top_inset,
                y: y1,
            },
            Vector2 {
                x: x2 - bottom_inset,
                y: y2,
            },
            Vector2 {
                x: x1 + bottom_inset,
                y: y2,
            },
        ];

        let r = radius.max(0.0);
        let sink = unsafe { geom.Open() }.map_err(|e| format!("PathGeometry::Open: {e}"))?;
        let mut started = false;
        for i in 0..4 {
            let p_prev = corners[(i + 3) % 4];
            let p_curr = corners[i];
            let p_next = corners[(i + 1) % 4];

            let v1x = p_prev.x - p_curr.x;
            let v1y = p_prev.y - p_curr.y;
            let l1 = (v1x * v1x + v1y * v1y).sqrt().max(1e-4);

            let v2x = p_next.x - p_curr.x;
            let v2y = p_next.y - p_curr.y;
            let l2 = (v2x * v2x + v2y * v2y).sqrt().max(1e-4);

            let rr = r.min(l1 * 0.42).min(l2 * 0.42);
            let p_in = Vector2 {
                x: p_curr.x + (v1x / l1) * rr,
                y: p_curr.y + (v1y / l1) * rr,
            };
            let p_out = Vector2 {
                x: p_curr.x + (v2x / l2) * rr,
                y: p_curr.y + (v2y / l2) * rr,
            };

            unsafe {
                if !started {
                    sink.BeginFigure(p_in, D2D1_FIGURE_BEGIN_FILLED);
                    started = true;
                } else {
                    sink.AddLine(p_in);
                }
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT {
                    point1: p_curr,
                    point2: p_out,
                });
            }
        }
        unsafe {
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()
                .map_err(|e| format!("PathGeometry::Close: {e}"))?;
        }
        Ok(geom)
    }

    pub fn create_text_format(
        &self,
        family: &str,
        size_px: f32,
        bold: bool,
        italic: bool,
    ) -> Result<IDWriteTextFormat, String> {
        let fam = HSTRING::from(if family.trim().is_empty() {
            "Segoe UI"
        } else {
            family.trim()
        });
        let locale = HSTRING::from("es-MX");
        let weight = if bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let style = if italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        unsafe {
            self.dwrite_factory.CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                weight,
                style,
                DWRITE_FONT_STRETCH_NORMAL,
                size_px.max(6.0),
                PCWSTR(locale.as_ptr()),
            )
        }
        .map_err(|e| format!("CreateTextFormat: {e}"))
    }
}

fn create_d3d11_device() -> Result<ID3D11Device, String> {
    let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
    let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut device = None;
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                HMODULE::default(),
                flags,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )
        };
        if res.is_ok() {
            if let Some(dev) = device {
                return Ok(dev);
            }
        }
    }
    Err("No se pudo inicializar D3D11 (Hardware ni WARP)".to_string())
}

fn bind_back_buffer(
    swap_chain: &IDXGISwapChain1,
    d2d_ctx: &ID2D1DeviceContext,
) -> Result<(), String> {
    let surface: IDXGISurface =
        unsafe { swap_chain.GetBuffer(0) }.map_err(|e| format!("GetBuffer(0): {e}"))?;
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    let target = unsafe { d2d_ctx.CreateBitmapFromDxgiSurface(&surface, Some(&props)) }
        .map_err(|e| format!("CreateBitmapFromDxgiSurface: {e}"))?;
    unsafe {
        d2d_ctx.SetTarget(&target);
    }
    Ok(())
}

pub fn load_bitmap_from_bgra_ctx(
    d2d_ctx: &ID2D1DeviceContext,
    width: u32,
    height: u32,
    bgra_premul: &[u8],
) -> Result<ID2D1Bitmap1, String> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || bgra_premul.len() < expected {
        return Err("Buffer BGRA inválido para bitmap D2D".to_string());
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
        colorContext: std::mem::ManuallyDrop::new(None),
    };
    unsafe {
        d2d_ctx.CreateBitmap(
            windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width, height },
            Some(bgra_premul.as_ptr().cast::<c_void>()),
            width * 4,
            &props,
        )
    }
    .map_err(|e| format!("CreateBitmap(BGRA): {e}"))
}

/// Calcula un factor de escala (>= 1.0, máximo 1.45) para recortar márgenes transparentes
/// y estandarizar visualmente el tamaño de iconos distintos.
pub fn compute_alpha_trim_ratio(bgra: &[u8], w: u32, h: u32) -> f32 {
    if w < 4 || h < 4 || bgra.len() < (w as usize * h as usize * 4) {
        return 1.0;
    }
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..h {
        let row = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let a = bgra[row + (x as usize) * 4 + 3];
            if a > 16 {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    if max_x <= min_x || max_y <= min_y {
        return 1.0;
    }
    let occ_w = (max_x - min_x + 1) as f32;
    let occ_h = (max_y - min_y + 1) as f32;
    let max_occ = occ_w.max(occ_h);
    let side = (w.max(h) as f32) * 0.86;
    if max_occ < 4.0 {
        return 1.0;
    }
    (side / max_occ).clamp(1.0, 1.42)
}

/// Convierte `#RRGGBB` o `#RGB` en `(r, g, b)`.
pub fn parse_hex_rgb(hex: &str) -> (u8, u8, u8) {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        let r = u8::from_str_radix(&clean[0..2], 16).unwrap_or(30);
        let g = u8::from_str_radix(&clean[2..4], 16).unwrap_or(34);
        let b = u8::from_str_radix(&clean[4..6], 16).unwrap_or(45);
        (r, g, b)
    } else if clean.len() == 3 {
        let r = u8::from_str_radix(&clean[0..1], 16).unwrap_or(2) * 17;
        let g = u8::from_str_radix(&clean[1..2], 16).unwrap_or(2) * 17;
        let b = u8::from_str_radix(&clean[2..3], 16).unwrap_or(3) * 17;
        (r, g, b)
    } else {
        (30, 34, 45)
    }
}

/// Convierte un color `#RRGGBB` o `#RGB` y opacidad `0..=1` a `D2D1_COLOR_F`.
pub fn parse_hex_color(hex: &str, alpha: f32) -> D2D1_COLOR_F {
    let (r, g, b) = parse_hex_rgb(hex);
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: alpha.clamp(0.0, 1.0),
    }
}
