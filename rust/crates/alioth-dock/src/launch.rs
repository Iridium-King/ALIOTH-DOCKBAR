use crate::layout::ItemKind;
use crate::settings_server;
use std::path::Path;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_D, VK_LWIN,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Ejecuta un ítem de la dockbar (`app` y acciones del sistema / ajustes).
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
) {
    match kind {
        ItemKind::App => {
            if target.trim().is_empty() {
                return;
            }
            let verb = if run_as_admin { "runas" } else { "open" };
            shell_exec(verb, target, args, name, log);
        }
        ItemKind::Action => match action_type.trim().to_ascii_lowercase().as_str() {
            "dock_settings" | "settings" | "open_settings" => {
                match settings_server::open_settings_ui(config_path, notify_hwnd, None, None, None)
                {
                    Ok(port) => {
                        log(&format!(
                            "[Settings] Panel abierto en http://127.0.0.1:{port}/"
                        ));
                    }
                    Err(e) => {
                        log(&format!("[Settings] Error abriendo configuración: {e}"));
                    }
                }
            }
            "show_desktop" => {
                toggle_show_desktop();
                log("[Action] show_desktop ejecutado (Win+D)");
            }
            "snipping_tool" => {
                shell_exec("open", "ms-screenclip:", "", "Recortes", log);
            }
            "recycle_bin" => {
                shell_exec(
                    "open",
                    "explorer.exe",
                    "shell:RecycleBinFolder",
                    "Papelera",
                    log,
                );
            }
            "lock_pc" => {
                let _ = unsafe { LockWorkStation() };
                log("[Action] lock_pc ejecutado");
            }
            "taskmgr" => {
                shell_exec("open", "taskmgr.exe", "", "Administrador de tareas", log);
            }
            other => {
                log(&format!(
                    "[Action] Acción '{other}' ('{name}') registrada (no implementada aún)"
                ));
            }
        },
        other => {
            log(&format!(
                "[Click] Ítem '{name}' ({other:?}) pulsado (sin acción en prototipo)"
            ));
        }
    }
}

fn shell_exec(verb: &str, target: &str, args: &str, label: &str, log: &mut dyn FnMut(&str)) {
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
    } else {
        log(&format!("[Launch] Abierto '{label}' -> {target}"));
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
