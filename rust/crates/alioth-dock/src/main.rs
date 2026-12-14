#![windows_subsystem = "windows"]

mod gfx;
mod icons;
mod launch;
mod layout;
mod window;

use alioth_core::config::Config;
use alioth_core::instance::InstanceMutex;
use alioth_core::paths::{app_dir, data_dir};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

struct ComGuard;

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}

struct Logger {
    file: Option<std::fs::File>,
}

impl Logger {
    fn new(path: PathBuf) -> Self {
        let file = OpenOptions::new().create(true).append(true).open(path).ok();
        Self { file }
    }

    fn log(&mut self, msg: &str) {
        if let Some(f) = self.file.as_mut() {
            let _ = writeln!(f, "{msg}");
            let _ = f.flush();
        }
    }
}

fn parse_args() -> (Option<PathBuf>, i32) {
    let mut config_path: Option<PathBuf> = None;
    let mut y_offset: i32 = 0;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                if let Some(val) = args.next() {
                    config_path = Some(PathBuf::from(val));
                }
            }
            "--y-offset" => {
                if let Some(val) = args.next() {
                    if let Ok(parsed) = val.trim().parse::<i32>() {
                        y_offset = parsed;
                    }
                }
            }
            _ => {}
        }
    }
    (config_path, y_offset)
}

fn resolve_config_path(cli_path: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli_path {
        return p;
    }
    let data_cfg = data_dir().join("config.json");
    if data_cfg.exists() {
        return data_cfg;
    }
    app_dir().join("config.json")
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut logger = Logger::new(data_dir().join("alioth-dock-rs.log"));
    logger.log("=== Iniciando alioth-dock (prototipo Rust) ===");

    let _mutex = match InstanceMutex::acquire() {
        Ok(Some(m)) => m,
        Ok(None) => {
            logger.log("[Startup] Ya existe otra instancia de alioth-dock ejecutándose. Saliendo.");
            return;
        }
        Err(e) => {
            logger.log(&format!("[Startup] Error de mutex: {e}"));
            return;
        }
    };

    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        logger.log(&format!("[COM] CoInitializeEx falló: {e}"));
        return;
    }
    let _com = ComGuard;

    let (cli_cfg, y_offset) = parse_args();
    let cfg_path = resolve_config_path(cli_cfg);
    logger.log(&format!(
        "[Config] Cargando '{}' (y_offset={y_offset})",
        cfg_path.display()
    ));

    let cfg = match Config::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => {
            logger.log(&format!("[Config] Error: {e}"));
            return;
        }
    };

    if let Err(e) = window::run_dock(cfg, y_offset, &mut |m| logger.log(m)) {
        logger.log(&format!("[Dock] Error fatal: {e}"));
    } else {
        logger.log("=== alioth-dock finalizado correctamente ===");
    }
}
