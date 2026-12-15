use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, VK_SPACE,
};

pub const HOTKEY_SPOTLIGHT_ID: i32 = 1001;
pub const HOTKEY_LAUNCHPAD_ID: i32 = 1002;

struct HotkeyCandidate {
    mods: HOT_KEY_MODIFIERS,
    vk: u32,
    label: &'static str,
}

const SPOTLIGHT_CANDIDATES: [HotkeyCandidate; 3] = [
    HotkeyCandidate {
        mods: HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_ALT.0 | MOD_NOREPEAT.0),
        vk: VK_SPACE.0 as u32,
        label: "Win+Alt+Space",
    },
    HotkeyCandidate {
        mods: HOT_KEY_MODIFIERS(MOD_ALT.0 | MOD_NOREPEAT.0),
        vk: VK_SPACE.0 as u32,
        label: "Alt+Space",
    },
    HotkeyCandidate {
        mods: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: VK_SPACE.0 as u32,
        label: "Ctrl+Shift+Space",
    },
];

const LAUNCHPAD_CANDIDATES: [HotkeyCandidate; 3] = [
    HotkeyCandidate {
        mods: HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_ALT.0 | MOD_NOREPEAT.0),
        vk: b'A' as u32,
        label: "Win+Alt+A",
    },
    HotkeyCandidate {
        mods: HOT_KEY_MODIFIERS(MOD_CONTROL.0 | MOD_ALT.0 | MOD_NOREPEAT.0),
        vk: VK_SPACE.0 as u32,
        label: "Ctrl+Alt+Space",
    },
    HotkeyCandidate {
        mods: HOT_KEY_MODIFIERS(MOD_WIN.0 | MOD_SHIFT.0 | MOD_NOREPEAT.0),
        vk: b'F' as u32,
        label: "Win+Shift+F",
    },
];

/// Registra atajos globales sin hooks (`RegisterHotKey`), seguro para equipos corporativos.
pub struct HotkeyManager {
    hwnd: HWND,
    registered_ids: Vec<i32>,
    pub spotlight_label: Option<&'static str>,
    pub launchpad_label: Option<&'static str>,
}

impl HotkeyManager {
    pub fn register(hwnd: HWND, log: &mut dyn FnMut(&str)) -> Self {
        let mut mgr = Self {
            hwnd,
            registered_ids: Vec::new(),
            spotlight_label: None,
            launchpad_label: None,
        };
        mgr.spotlight_label = mgr.try_register(HOTKEY_SPOTLIGHT_ID, &SPOTLIGHT_CANDIDATES, log);
        mgr.launchpad_label = mgr.try_register(HOTKEY_LAUNCHPAD_ID, &LAUNCHPAD_CANDIDATES, log);
        mgr
    }

    fn try_register(
        &mut self,
        id: i32,
        candidates: &[HotkeyCandidate],
        log: &mut dyn FnMut(&str),
    ) -> Option<&'static str> {
        for cand in candidates {
            let res = unsafe { RegisterHotKey(Some(self.hwnd), id, cand.mods, cand.vk) };
            if res.is_ok() {
                self.registered_ids.push(id);
                log(&format!("[HOTKEYS] Registrado id={id} ({})", cand.label));
                return Some(cand.label);
            }
        }
        log(&format!(
            "[HOTKEYS] Ningún atajo disponible para id={id} (probados {} candidatos)",
            candidates.len()
        ));
        None
    }
}

impl Drop for HotkeyManager {
    fn drop(&mut self) {
        for &id in &self.registered_ids {
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), id) };
        }
        self.registered_ids.clear();
    }
}
