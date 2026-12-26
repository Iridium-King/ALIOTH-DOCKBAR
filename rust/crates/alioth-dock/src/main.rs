#![windows_subsystem = "windows"]

mod app_catalog;
mod autohide;
mod clock;
mod desktop_groups;
mod desktop_widgets;
mod effects;
mod flyout;
mod gfx;
mod hotkeys;
mod icon_extract;
mod icons;
mod launch;
mod launchpad;
mod layout;
mod media_capsule;
mod menu;
mod preview;
mod running_windows;
mod settings_server;
mod side_panels;
mod spotlight;
mod surface;
mod time_alerts;
mod wallpaper_layer;
mod weather;
mod window;

use alioth_core::config::Config;
use alioth_core::instance::InstanceMutex;
use alioth_core::paths::{app_dir, data_dir, resource_dir};
use settings_server::{WM_APP_OPEN_SETTINGS, WM_APP_REVEAL_DOCK};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW};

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

struct CliOptions {
    config_path: Option<PathBuf>,
    y_offset: i32,
    start_settings_server: bool,
    open_settings: bool,
    desktop_group_recovery: bool,
}

fn parse_args() -> CliOptions {
    let mut opts = CliOptions {
        config_path: None,
        y_offset: 0,
        start_settings_server: false,
        open_settings: false,
        desktop_group_recovery: false,
    };

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => {
                if let Some(val) = args.next() {
                    opts.config_path = Some(PathBuf::from(val));
                }
            }
            "--y-offset" => {
                if let Some(val) = args.next() {
                    if let Ok(parsed) = val.trim().parse::<i32>() {
                        opts.y_offset = parsed;
                    }
                }
            }
            "--start-settings-server" => {
                opts.start_settings_server = true;
            }
            "--open-settings" => {
                opts.open_settings = true;
            }
            "--desktop-group-recovery" => {
                opts.desktop_group_recovery = true;
            }
            _ => {}
        }
    }
    opts
}

fn resolve_config_path(cli_path: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli_path {
        return p;
    }
    let data_cfg = data_dir().join("config.json");
    if data_cfg.exists() {
        return data_cfg;
    }
    let res_cfg = resource_dir().join("config.json");
    if res_cfg.exists() {
        return res_cfg;
    }
    app_dir().join("config.json")
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let opts = parse_args();
    if opts.desktop_group_recovery {
        desktop_groups::restore_explorer_desktop_icons();
        return;
    }
    let mut logger = Logger::new(data_dir().join("alioth-dock-rs.log"));
    logger.log("=== Iniciando alioth-dock (Rust) ===");

    let _mutex = match InstanceMutex::acquire() {
        Ok(Some(m)) => m,
        Ok(None) => {
            if let Ok(existing) =
                unsafe { FindWindowW(w!("AliothDockbarProtoWnd"), PCWSTR::null()) }
            {
                if !existing.is_invalid() {
                    unsafe {
                        let _ =
                            PostMessageW(Some(existing), WM_APP_REVEAL_DOCK, WPARAM(0), LPARAM(0));
                        if opts.open_settings {
                            let _ = PostMessageW(
                                Some(existing),
                                WM_APP_OPEN_SETTINGS,
                                WPARAM(0),
                                LPARAM(0),
                            );
                        }
                    }
                    logger.log(
                        "[Startup] Instancia existente detectada -> señal de mostrar enviada.",
                    );
                    return;
                }
            }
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

    let cfg_path = resolve_config_path(opts.config_path);
    logger.log(&format!(
        "[Config] Cargando '{}' (y_offset={})",
        cfg_path.display(),
        opts.y_offset
    ));

    let cfg = match Config::load(&cfg_path) {
        Ok(c) => c,
        Err(e) => {
            logger.log(&format!("[Config] Error: {e}"));
            return;
        }
    };

    if let Err(e) = window::run_dock(
        cfg,
        opts.y_offset,
        opts.start_settings_server,
        opts.open_settings,
        &mut |m| logger.log(m),
    ) {
        logger.log(&format!("[Dock] Error fatal: {e}"));
    } else {
        logger.log("=== alioth-dock finalizado correctamente ===");
    }
}
