use crate::layout::ItemKind;
use crate::settings_server;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_D, VK_LWIN,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, PostQuitMessage, IDYES, MB_ICONQUESTION, MB_TOPMOST, MB_YESNO, SW_SHOWNORMAL,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default, Clone, Copy)]
pub struct LaunchOutcome {
    pub executed: bool,
    pub post_show_desktop: bool,
}

/// Ejecuta un ítem de la dockbar o carpeta (`app`, `action`, `clock`, `battery`).
#[allow(clippy::too_many_arguments)]
pub fn execute_item(
    kind: ItemKind,
    name: &str,
    target: &str,
    args: &str,
    action_type: &str,
    run_as_admin: bool,
    config_path: &Path,
    notify_hwnd: usize,
    log: &mut dyn FnMut(&str),
) -> LaunchOutcome {
    match kind {
        ItemKind::App => {
            if target.trim().is_empty() {
                return LaunchOutcome::default();
            }
            let verb = if run_as_admin { "runas" } else { "open" };
            let ok = shell_exec(verb, target, args, name, log);
            LaunchOutcome {
                executed: ok,
                post_show_desktop: false,
            }
        }
        ItemKind::Clock => {
            let ok = shell_exec("open", "ms-settings:dateandtime", "", "Fecha y hora", log);
            LaunchOutcome {
                executed: ok,
                post_show_desktop: false,
            }
        }
        ItemKind::Battery => {
            let ok = shell_exec(
                "open",
                "ms-settings:powersleep",
                "",
                "Energía y batería",
                log,
            );
            LaunchOutcome {
                executed: ok,
                post_show_desktop: false,
            }
        }
        ItemKind::Action => match action_type.trim().to_ascii_lowercase().as_str() {
            "dock_settings" | "open_settings" => {
                match settings_server::open_settings_ui(config_path, notify_hwnd, None, None, None)
                {
                    Ok(port) => {
                        log(&format!(
                            "[Settings] Panel abierto en http://127.0.0.1:{port}/"
                        ));
                        LaunchOutcome {
                            executed: true,
                            post_show_desktop: false,
                        }
                    }
                    Err(e) => {
                        log(&format!("[Settings] Error abriendo configuración: {e}"));
                        LaunchOutcome::default()
                    }
                }
            }
            "dock_exit" => {
                unsafe {
                    PostQuitMessage(0);
                }
                LaunchOutcome {
                    executed: true,
                    post_show_desktop: false,
                }
            }
            "settings" => {
                let ok = shell_exec("open", "ms-settings:", "", "Configuración de Windows", log);
                LaunchOutcome {
                    executed: ok,
                    post_show_desktop: false,
                }
            }
            "display_settings" => LaunchOutcome {
                executed: shell_exec("open", "ms-settings:display", "", "Pantalla", log),
                post_show_desktop: false,
            },
            "sound_settings" => LaunchOutcome {
                executed: shell_exec("open", "ms-settings:sound", "", "Sonido", log),
                post_show_desktop: false,
            },
            "apps_features" => LaunchOutcome {
                executed: shell_exec(
                    "open",
                    "ms-settings:appsfeatures",
                    "",
                    "Desinstalar Apps",
                    log,
                ),
                post_show_desktop: false,
            },
            "network_settings" => LaunchOutcome {
                executed: shell_exec("open", "ms-settings:network", "", "Red e Internet", log),
                post_show_desktop: false,
            },
            "bluetooth_settings" => LaunchOutcome {
                executed: shell_exec("open", "ms-settings:bluetooth", "", "Bluetooth", log),
                post_show_desktop: false,
            },
            "control_panel" => LaunchOutcome {
                executed: shell_exec("open", "control.exe", "", "Panel de Control", log),
                post_show_desktop: false,
            },
            "show_desktop" => {
                toggle_show_desktop();
                log("[Action] show_desktop ejecutado (Win+D)");
                LaunchOutcome {
                    executed: true,
                    post_show_desktop: true,
                }
            }
            "snipping_tool" => LaunchOutcome {
                executed: shell_exec("open", "ms-screenclip:", "", "Recortes", log),
                post_show_desktop: false,
            },
            "recycle_bin" => LaunchOutcome {
                executed: shell_exec(
                    "open",
                    "explorer.exe",
                    "::{645FF040-5081-101B-9F08-00AA002F954E}",
                    "Papelera de Reciclaje",
                    log,
                ),
                post_show_desktop: false,
            },
            "taskmgr" => LaunchOutcome {
                executed: shell_exec("open", "taskmgr.exe", "", "Administrador de tareas", log),
                post_show_desktop: false,
            },
            "lock_pc" => {
                let _ = unsafe { LockWorkStation() };
                log("[Action] lock_pc ejecutado");
                LaunchOutcome {
                    executed: true,
                    post_show_desktop: false,
                }
            }
            "shutdown_pc" => LaunchOutcome {
                executed: confirm_and_power(
                    "Confirmar apagado",
                    "¿Deseas apagar el equipo ahora?",
                    &["/s", "/t", "0"],
                    log,
                ),
                post_show_desktop: false,
            },
            "restart_pc" => LaunchOutcome {
                executed: confirm_and_power(
                    "Confirmar reinicio",
                    "¿Deseas reiniciar el equipo ahora?",
                    &["/r", "/t", "0"],
                    log,
                ),
                post_show_desktop: false,
            },
            "logoff_pc" => LaunchOutcome {
                executed: confirm_and_power(
                    "Confirmar cierre de sesión",
                    "¿Deseas cerrar la sesión actual?",
                    &["/l"],
                    log,
                ),
                post_show_desktop: false,
            },
            other => {
                log(&format!(
                    "[Action] Acción '{other}' ('{name}') registrada (no implementada aún)"
                ));
                LaunchOutcome::default()
            }
        },
        other => {
            log(&format!(
                "[Click] Ítem '{name}' ({other:?}) pulsado sin ejecutable directo"
            ));
            LaunchOutcome::default()
        }
    }
}

pub fn shell_exec(
    verb: &str,
    target: &str,
    args: &str,
    label: &str,
    log: &mut dyn FnMut(&str),
) -> bool {
    let h_verb = HSTRING::from(verb);
    let h_target = HSTRING::from(target);
    let h_args = HSTRING::from(args);
    let args_ptr = if args.trim().is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(h_args.as_ptr())
    };
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(h_verb.as_ptr()),
            PCWSTR(h_target.as_ptr()),
            args_ptr,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = res.0 as isize;
    if code <= 32 {
        log(&format!(
            "[Launch] ShellExecuteW falló para '{label}' ({target}): código={code}"
        ));
        false
    } else {
        log(&format!("[Launch] Abierto '{label}' -> {target}"));
        true
    }
}

pub fn open_file_location(target: &str, log: &mut dyn FnMut(&str)) {
    let clean = target.trim().trim_matches('"');
    if clean.is_empty() || !Path::new(clean).exists() {
        return;
    }
    let arg = format!("/select,\"{clean}\"");
    let _ = shell_exec("open", "explorer.exe", &arg, "Ubicación de archivo", log);
}

fn confirm_and_power(
    title: &str,
    question: &str,
    shutdown_args: &[&str],
    log: &mut dyn FnMut(&str),
) -> bool {
    let h_title = HSTRING::from(title);
    let h_msg = HSTRING::from(question);
    let choice = unsafe {
        MessageBoxW(
            None,
            PCWSTR(h_msg.as_ptr()),
            PCWSTR(h_title.as_ptr()),
            MB_YESNO | MB_ICONQUESTION | MB_TOPMOST,
        )
    };
    if choice != IDYES {
        log(&format!("[Power] Acción cancelada por usuario: {title}"));
        return false;
    }
    match Command::new("shutdown.exe")
        .args(shutdown_args)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    {
        Ok(_) => {
            log(&format!(
                "[Power] Ejecutando shutdown.exe {:?}",
                shutdown_args
            ));
            true
        }
        Err(e) => {
            log(&format!("[Power] Error ejecutando shutdown.exe: {e}"));
            false
        }
    }
}

fn toggle_show_desktop() {
    let inputs = [
        KEYBDINPUT {
            wVk: VK_LWIN,
            wScan: 0,
            dwFlags: Default::default(),
            time: 0,
            dwExtraInfo: 0,
        },
        KEYBDINPUT {
            wVk: VK_D,
            wScan: 0,
            dwFlags: Default::default(),
            time: 0,
            dwExtraInfo: 0,
        },
        KEYBDINPUT {
            wVk: VK_D,
            wScan: 0,
            dwFlags: KEYEVENTF_KEYUP,
            time: 0,
            dwExtraInfo: 0,
        },
        KEYBDINPUT {
            wVk: VK_LWIN,
            wScan: 0,
            dwFlags: KEYEVENTF_KEYUP,
            time: 0,
            dwExtraInfo: 0,
        },
    ];
    let wrapped: [INPUT; 4] = inputs.map(|ki| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    });
    unsafe {
        let _ = SendInput(&wrapped, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Abre el Menú Inicio nativo de Windows (`Win` tap) cuando `launcher_mode == "windows"`.
pub fn open_start_menu() {
    let inputs = [
        KEYBDINPUT {
            wVk: VK_LWIN,
            wScan: 0,
            dwFlags: Default::default(),
            time: 0,
            dwExtraInfo: 0,
        },
        KEYBDINPUT {
            wVk: VK_LWIN,
            wScan: 0,
            dwFlags: KEYEVENTF_KEYUP,
            time: 0,
            dwExtraInfo: 0,
        },
    ];
    let wrapped: [INPUT; 2] = inputs.map(|ki| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki },
    });
    unsafe {
        let _ = SendInput(&wrapped, std::mem::size_of::<INPUT>() as i32);
    }
}
