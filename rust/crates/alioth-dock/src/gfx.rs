use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1,
    ID2D1PathGeometry, ID2D1StrokeStyle, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_SOLID, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES, D2D1_UNIT_MODE_PIXELS,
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
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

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

    pub fn create_round_stroke_style(&self) -> Result<ID2D1StrokeStyle, String> {
        let props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 2.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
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
