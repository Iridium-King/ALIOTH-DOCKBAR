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

/// Devuelve el directorio raíz de recursos de la aplicación: busca `settings.html`
/// o `assets/` en `app_dir()`, sus directorios padre (hasta 10 niveles, útil en
/// `target/release` o `target/debug/build/.../out`) y `current_dir()`.
pub fn resource_dir() -> PathBuf {
    let exe_dir = app_dir();
    for cand in std::iter::once(exe_dir.as_path()).chain(exe_dir.ancestors().skip(1).take(10)) {
        if cand.join("settings.html").is_file() || cand.join("assets").is_dir() {
            return cand.to_path_buf();
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for cand in std::iter::once(cwd.as_path()).chain(cwd.ancestors().skip(1).take(4)) {
            if cand.join("settings.html").is_file() || cand.join("assets").is_dir() {
                return cand.to_path_buf();
            }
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
    for base in [resource_dir(), app_dir()] {
        let mut cand = base;
        for part in parts {
            cand.push(part);
        }
        if cand.exists() {
            return cand;
        }
    }
    external
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_dir_returns_existing_path_or_fallback() {
        let r = resource_dir();
        assert!(!r.as_os_str().is_empty());
    }
}
