use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{GENERIC_WRITE, HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
    IWICImagingFactory, WICBitmapEncoderNoCache,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON,
    SHGFI_LARGEICON, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetClassLongPtrW, GetIconInfo, SendMessageTimeoutW, GCLP_HICON, GCLP_HICONSM,
    HICON, ICONINFO, ICON_BIG, ICON_SMALL2, SMTO_ABORTIFHUNG, WM_GETICON,
};

struct ThreadComGuard(bool);

impl ThreadComGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}

impl Drop for ThreadComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn fnv1a_64(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn resolve_parsing_target(target: &str, args: &str) -> String {
    let clean_t = target.trim().trim_matches('"');
    let clean_a = args.trim().trim_matches('"');
    let low_t = clean_t.to_ascii_lowercase();
    let low_a = clean_a.to_ascii_lowercase();
    if (low_t == "explorer.exe" || low_t == "explorer" || low_t.ends_with("\\explorer.exe"))
        && low_a.starts_with("shell:")
    {
        return clean_a.to_string();
    }
    if low_t.starts_with("shell:") {
        return clean_t.to_string();
    }
    clean_t.to_string()
}

/// Extrae el icono nativo de un `.exe`, `.lnk`, carpeta o `shell:AppsFolder\...` a PNG en `cache_dir`.
pub fn extract_icon_to_png(
    target: &str,
    args: &str,
    cache_dir: &Path,
    size: u32,
) -> Option<PathBuf> {
    let parsing = resolve_parsing_target(target, args);
    if parsing.is_empty() {
        return None;
    }

    let sz = size.clamp(48, 256);
    let _ = fs::create_dir_all(cache_dir);
    let cache_key = format!("{}|{}|{}", parsing.to_ascii_lowercase(), args.trim(), sz);
    let png_path = cache_dir.join(format!("rs_{:016x}.png", fnv1a_64(&cache_key)));
    if png_path.exists() {
        return Some(png_path);
    }

    let _com = ThreadComGuard::enter();
    let (w, h, bgra) = extract_path_bgra(&parsing, sz)?;
    if save_bgra_png(&png_path, w, h, &bgra).is_ok() {
        Some(png_path)
    } else {
        None
    }
}

/// Extrae icono BGRA premultiplicado (listo para `GfxContext::load_bitmap_from_bgra`) de un HWND vivo,
/// o bien desde su `shell:AppsFolder\{aumid}` o `exe_path`.
pub fn extract_window_icon_bgra(
    hwnd: HWND,
    exe_path: &str,
    aumid: &str,
    size: u32,
) -> Option<(u32, u32, Vec<u8>)> {
    let _com = ThreadComGuard::enter();
    let sz = size.clamp(32, 128);
    if !aumid.trim().is_empty() {
        let shell_name = format!("shell:AppsFolder\\{}", aumid.trim());
        if let Some((w, h, mut bgra)) = extract_shell_factory_bgra(&shell_name, sz, false) {
            premultiply_bgra(&mut bgra);
            return Some((w, h, bgra));
        }
    }

    if !hwnd.0.is_null() {
        if let Some(hicon) = get_window_hicon(hwnd) {
            if let Some((w, h, mut bgra)) = hicon_to_bgra(hicon) {
                premultiply_bgra(&mut bgra);
                return Some((w, h, bgra));
            }
        }
    }

    if !exe_path.trim().is_empty() {
        if let Some((w, h, mut bgra)) = extract_path_bgra(exe_path, sz) {
            premultiply_bgra(&mut bgra);
            return Some((w, h, bgra));
        }
    }
    None
}

fn extract_path_bgra(parsing_name: &str, size: u32) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(img) = extract_shell_factory_bgra(parsing_name, size, true) {
        return Some(img);
    }
    if let Some(img) = extract_shell_factory_bgra(parsing_name, size, false) {
        return Some(img);
    }
    extract_shgetfileinfo_bgra(parsing_name)
}

fn extract_shell_factory_bgra(
    parsing_name: &str,
    size: u32,
    icon_only: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let h_name = HSTRING::from(parsing_name);
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(h_name.as_ptr()), None) }.ok()?;
    let flags = if icon_only {
        SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK
    } else {
        SIIGBF_BIGGERSIZEOK
    };
    let hbm = unsafe {
        factory.GetImage(
            SIZE {
                cx: size as i32,
                cy: size as i32,
            },
            flags,
        )
    }
    .ok()?;
    if hbm.is_invalid() {
        return None;
    }
    let res = hbitmap_to_bgra(hbm, None);
    unsafe {
        let _ = DeleteObject(hbm.into());
    }
    res
}

fn extract_shgetfileinfo_bgra(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let h_path = HSTRING::from(path);
    let mut sfi = SHFILEINFOW::default();
    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(h_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    if res == 0 || sfi.hIcon.is_invalid() {
        return None;
    }
    let out = hicon_to_bgra(sfi.hIcon);
    unsafe {
        let _ = DestroyIcon(sfi.hIcon);
    }
    out
}

fn get_window_hicon(hwnd: HWND) -> Option<HICON> {
    for &kind in &[ICON_BIG, ICON_SMALL2] {
        let mut res: usize = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                80,
                Some(&mut res),
            )
        };
        if sent.0 != 0 && res != 0 {
            return Some(HICON(res as *mut c_void));
        }
    }
    for &idx in &[GCLP_HICON, GCLP_HICONSM] {
        let val = unsafe { GetClassLongPtrW(hwnd, idx) };
        if val != 0 {
            return Some(HICON(val as *mut c_void));
        }
    }
    None
}

fn hicon_to_bgra(hicon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    let mut ii = ICONINFO::default();
    if unsafe { GetIconInfo(hicon, &mut ii) }.is_err() {
        return None;
    }
    let out = if !ii.hbmColor.is_invalid() {
        let mask = (!ii.hbmMask.is_invalid()).then_some(ii.hbmMask);
        hbitmap_to_bgra(ii.hbmColor, mask)
    } else {
        None
    };
    unsafe {
        if !ii.hbmColor.is_invalid() {
            let _ = DeleteObject(ii.hbmColor.into());
        }
        if !ii.hbmMask.is_invalid() {
            let _ = DeleteObject(ii.hbmMask.into());
        }
    }
    out
}

fn read_dib_32(hbm: HBITMAP) -> Option<(u32, u32, Vec<u8>)> {
    let mut bm = BITMAP::default();
    let got = unsafe {
        GetObjectW(
            hbm.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bm as *mut BITMAP).cast::<c_void>()),
        )
    };
    if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
        return None;
    }
    let w = bm.bmWidth as u32;
    let h = bm.bmHeight as u32;
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    let hdc = unsafe { GetDC(None) };
    let scan = unsafe {
        GetDIBits(
            hdc,
            hbm,
            0,
            h,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    unsafe {
        let _ = ReleaseDC(None, hdc);
    }
    if scan == 0 {
        return None;
    }
    Some((w, h, buf))
}

fn hbitmap_to_bgra(hbm: HBITMAP, mask: Option<HBITMAP>) -> Option<(u32, u32, Vec<u8>)> {
    let (w, h, mut buf) = read_dib_32(hbm)?;
    let has_any_alpha = buf.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
    if !has_any_alpha {
        if let Some(m_hbm) = mask {
            if let Some((mw, mh, m_buf)) = read_dib_32(m_hbm) {
                if mw == w && mh == h {
                    for (px, mpx) in buf
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(m_buf.as_chunks::<4>().0.iter())
                    {
                        // En HICON mask bitmaps: blanco (255) = transparente, negro (0) = opaco.
                        px[3] = if mpx[0] > 127 { 0 } else { 255 };
                    }
                    return Some((w, h, buf));
                }
            }
        }
        for px in buf.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
    }
    Some((w, h, buf))
}

pub fn premultiply_bgra(buf: &mut [u8]) {
    for px in buf.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            px[0] = ((u16::from(px[0]) * a + 127) / 255) as u8;
            px[1] = ((u16::from(px[1]) * a + 127) / 255) as u8;
            px[2] = ((u16::from(px[2]) * a + 127) / 255) as u8;
        }
    }
}

fn save_bgra_png(path: &Path, width: u32, height: u32, bgra: &[u8]) -> Result<(), String> {
    let wic: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| format!("WIC factory: {e}"))?;
    let stream = unsafe { wic.CreateStream() }.map_err(|e| format!("CreateStream: {e}"))?;
    let h_path = HSTRING::from(path.to_string_lossy().as_ref());
    unsafe { stream.InitializeFromFilename(PCWSTR(h_path.as_ptr()), GENERIC_WRITE.0) }
        .map_err(|e| format!("InitializeFromFilename: {e}"))?;

    let encoder = unsafe { wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()) }
        .map_err(|e| format!("CreateEncoder: {e}"))?;
    unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache) }
        .map_err(|e| format!("Encoder::Initialize: {e}"))?;

    let mut frame = None;
    let mut props = None;
    unsafe { encoder.CreateNewFrame(&mut frame, &mut props) }
        .map_err(|e| format!("CreateNewFrame: {e}"))?;
    let frame = frame.ok_or_else(|| "WIC frame vacío".to_string())?;
    unsafe {
        frame
            .Initialize(props.as_ref())
            .map_err(|e| format!("Frame::Initialize: {e}"))?;
        frame
            .SetSize(width, height)
            .map_err(|e| format!("Frame::SetSize: {e}"))?;
        let mut fmt = GUID_WICPixelFormat32bppBGRA;
        frame
            .SetPixelFormat(&mut fmt)
            .map_err(|e| format!("SetPixelFormat: {e}"))?;
        let stride = width * 4;
        frame
            .WritePixels(height, stride, bgra)
            .map_err(|e| format!("WritePixels: {e}"))?;
        frame.Commit().map_err(|e| format!("Frame::Commit: {e}"))?;
        encoder
            .Commit()
            .map_err(|e| format!("Encoder::Commit: {e}"))?;
    }
    Ok(())
}
