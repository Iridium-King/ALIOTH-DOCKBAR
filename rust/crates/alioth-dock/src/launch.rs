use crate::layout::ItemKind;
use windows::core::{HSTRING, PCWSTR};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, VK_D, VK_LWIN,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Ejecuta un ítem de la dockbar (solo `app` y acción `show_desktop` en el prototipo).
pub fn execute_item(
    kind: ItemKind,
    name: &str,
    target: &str,
    args: &str,
    action_type: &str,
    run_as_admin: bool,
    log: &mut dyn FnMut(&str),
) {
    match kind {
        ItemKind::App => {
            if target.trim().is_empty() {
                return;
            }
            let verb = if run_as_admin { "runas" } else { "open" };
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
                    "[Launch] ShellExecuteW falló para '{name}' ({target}): código={code}"
                ));
            } else {
                log(&format!("[Launch] Abierto '{name}' -> {target}"));
            }
        }
        ItemKind::Action => {
            if action_type.eq_ignore_ascii_case("show_desktop") {
                toggle_show_desktop();
                log("[Action] show_desktop ejecutado (Win+D)");
            } else {
                log(&format!(
                    "[Action] Acción '{action_type}' ('{name}') registrada (no implementada en prototipo)"
                ));
            }
        }
        other => {
            log(&format!(
                "[Click] Ítem '{name}' ({other:?}) pulsado (sin acción en prototipo)"
            ));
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
