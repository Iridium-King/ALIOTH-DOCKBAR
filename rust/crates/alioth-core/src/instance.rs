use std::ffi::c_void;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
};
use windows::Win32::System::StationsAndDesktops::{
    GetThreadDesktop, GetUserObjectInformationW, UOI_NAME,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThreadId, ReleaseMutex, WaitForSingleObject,
};

/// Devuelve el nombre sanitizado del escritorio actual de Windows (equivalente a `local_state.desktop_name`).
pub fn desktop_name() -> String {
    unsafe {
        let Ok(desktop) = GetThreadDesktop(GetCurrentThreadId()) else {
            return "Default".to_string();
        };
        if desktop.is_invalid() {
            return "Default".to_string();
        }
        let mut buf = [0u16; 128];
        let mut needed: u32 = 0;
        let ok = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(buf.as_mut_ptr() as *mut c_void),
            (buf.len() * std::mem::size_of::<u16>()) as u32,
            Some(&mut needed),
        );
        if ok.is_ok() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let raw = String::from_utf16_lossy(&buf[..len]);
            let clean: String = raw
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '_' })
                .collect();
            if !clean.is_empty() {
                return clean;
            }
        }
    }
    "Default".to_string()
}

/// Mutex de instancia única (`Local\AliothDockbarRs_Mutex_<desktop>`).
pub struct InstanceMutex {
    handle: HANDLE,
}

impl InstanceMutex {
    /// Intenta adquirir el mutex de instancia única para el escritorio actual.
    /// Devuelve `Ok(None)` si ya existe otra instancia corriendo.
    pub fn acquire() -> Result<Option<Self>, String> {
        let desk = desktop_name();
        let name = format!("Local\\AliothDockbarRs_Mutex_{desk}");
        let h_name = HSTRING::from(name);
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(h_name.as_ptr()))
                .map_err(|e| format!("CreateMutexW falló: {e}"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self { handle }))
        }
    }
}

impl Drop for InstanceMutex {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Bloqueo interproceso mediante Mutex nombrado de Windows (compatible con `local_state.InterProcessLock`).
pub struct InterProcessLock {
    handle: HANDLE,
}

impl InterProcessLock {
    pub fn acquire(name: &str, timeout_ms: u32) -> Result<Self, String> {
        let h_name = HSTRING::from(name);
        unsafe {
            let handle = CreateMutexW(None, false, PCWSTR(h_name.as_ptr()))
                .map_err(|e| format!("CreateMutexW('{name}') falló: {e}"))?;
            let wait = WaitForSingleObject(handle, timeout_ms);
            if wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED {
                let _ = CloseHandle(handle);
                return Err(format!("Timeout esperando el bloqueo '{name}'"));
            }
            Ok(Self { handle })
        }
    }
}

impl Drop for InterProcessLock {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = ReleaseMutex(self.handle);
                let _ = CloseHandle(self.handle);
            }
        }
    }
}
