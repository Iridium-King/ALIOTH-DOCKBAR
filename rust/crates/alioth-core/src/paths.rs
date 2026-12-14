use std::path::{Path, PathBuf};

/// Devuelve el directorio del ejecutable actual.
pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Devuelve el directorio escribible de datos/configuración:
/// `%LOCALAPPDATA%\AliothDockbar` cuando corre empaquetado como MSIX (`WindowsApps`),
/// o `app_dir()` en modo portable.
pub fn data_dir() -> PathBuf {
    let exe_dir = app_dir();
    let in_windows_apps = exe_dir
        .to_string_lossy()
        .to_ascii_lowercase()
        .contains("windowsapps");
    if in_windows_apps {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let dir = PathBuf::from(local_app_data).join("AliothDockbar");
            let _ = std::fs::create_dir_all(&dir);
            return dir;
        }
    }
    exe_dir
}

/// Resuelve un recurso relativo respecto al directorio de la aplicación (similar a `app_paths.py`).
pub fn resolve_resource<P: AsRef<Path>>(parts: &[P]) -> PathBuf {
    let data = data_dir();
    let mut external = data.clone();
    for part in parts {
        external.push(part);
    }
    if external.exists() {
        return external;
    }
    let mut bundled = app_dir();
    for part in parts {
        bundled.push(part);
    }
    if bundled.exists() {
        return bundled;
    }
    external
}
