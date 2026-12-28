//! SixM v0.4: keys, mouse buttons and controller buttons for client scripts' key mappings
//! (`RegisterKeyMapping`, `crates/sixm-lua-client/src/keys.rs`), and for capturing a new binding in the F8
//! menu's "Server key bindings" list.
//!
//! - Keyboard and mouse: `GetAsyncKeyState`, only while a window of this process is in front and SixM's menu
//!   isn't open or taking text ([`BLOCKED`]), so typing in another window or in the menu fires nothing.
//! - Controllers: XInput (`xinput1_4.dll`, loaded at first use), every connected pad (in split screen each
//!   game has `pad` set, and larp only sees one; scripts see the same pads larp polls).
//! - Not readable: the mouse wheel (it has no held state), mouse buttons 6-8, `NUMPADENTER` and
//!   `NUMPADEQUALS` (Windows gives them the same key as their main-keyboard twin), FiveM's `RAGE_EXTRA*` and
//!   Chatpad keys, and the PlayStation touchpad. Mappings on those get one log line saying so.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use sixm_lua_client::{Key, Mapper};

/// Set by the F8 menu while it's open or typing: script key mappings don't fire then.
pub static BLOCKED: AtomicBool = AtomicBool::new(false);

/// FiveM keyboard names and their Windows virtual keys.
pub const VKEYS: [(&str, i32); 116] = [
    ("BACK", 0x08), ("TAB", 0x09), ("RETURN", 0x0D), ("PAUSE", 0x13), ("CAPITAL", 0x14), ("ESCAPE", 0x1B), ("SPACE", 0x20),
    ("PAGEUP", 0x21), ("PAGEDOWN", 0x22), ("END", 0x23), ("HOME", 0x24), ("LEFT", 0x25), ("UP", 0x26), ("RIGHT", 0x27),
    ("DOWN", 0x28), ("SYSRQ", 0x2C), ("INSERT", 0x2D), ("DELETE", 0x2E),
    ("0", 0x30), ("1", 0x31), ("2", 0x32), ("3", 0x33), ("4", 0x34), ("5", 0x35), ("6", 0x36), ("7", 0x37), ("8", 0x38), ("9", 0x39),
    ("A", 0x41), ("B", 0x42), ("C", 0x43), ("D", 0x44), ("E", 0x45), ("F", 0x46), ("G", 0x47), ("H", 0x48), ("I", 0x49), ("J", 0x4A),
    ("K", 0x4B), ("L", 0x4C), ("M", 0x4D), ("N", 0x4E), ("O", 0x4F), ("P", 0x50), ("Q", 0x51), ("R", 0x52), ("S", 0x53), ("T", 0x54),
    ("U", 0x55), ("V", 0x56), ("W", 0x57), ("X", 0x58), ("Y", 0x59), ("Z", 0x5A), ("LWIN", 0x5B), ("RWIN", 0x5C), ("APPS", 0x5D),
    ("NUMPAD0", 0x60), ("NUMPAD1", 0x61), ("NUMPAD2", 0x62), ("NUMPAD3", 0x63), ("NUMPAD4", 0x64), ("NUMPAD5", 0x65),
    ("NUMPAD6", 0x66), ("NUMPAD7", 0x67), ("NUMPAD8", 0x68), ("NUMPAD9", 0x69), ("MULTIPLY", 0x6A), ("ADD", 0x6B),
    ("SUBTRACT", 0x6D), ("DECIMAL", 0x6E), ("DIVIDE", 0x6F),
    ("F1", 0x70), ("F2", 0x71), ("F3", 0x72), ("F4", 0x73), ("F5", 0x74), ("F6", 0x75), ("F7", 0x76), ("F8", 0x77), ("F9", 0x78),
    ("F10", 0x79), ("F11", 0x7A), ("F12", 0x7B), ("F13", 0x7C), ("F14", 0x7D), ("F15", 0x7E), ("F16", 0x7F), ("F17", 0x80),
    ("F18", 0x81), ("F19", 0x82), ("F20", 0x83), ("F21", 0x84), ("F22", 0x85), ("F23", 0x86), ("F24", 0x87),
    ("NUMLOCK", 0x90), ("SCROLL", 0x91), ("LSHIFT", 0xA0), ("RSHIFT", 0xA1), ("LCONTROL", 0xA2), ("RCONTROL", 0xA3),
    ("LMENU", 0xA4), ("RMENU", 0xA5), ("SEMICOLON", 0xBA), ("EQUALS", 0xBB), ("COMMA", 0xBC), ("MINUS", 0xBD), ("PERIOD", 0xBE),
    ("SLASH", 0xBF), ("GRAVE", 0xC0), ("LBRACKET", 0xDB), ("BACKSLASH", 0xDC), ("RBRACKET", 0xDD), ("APOSTROPHE", 0xDE),
    ("OEM_102", 0xE2),
];

/// FiveM mouse button names and their virtual keys.
pub const VMOUSE: [(&str, i32); 5] =
    [("MOUSE_LEFT", 0x01), ("MOUSE_RIGHT", 0x02), ("MOUSE_MIDDLE", 0x04), ("MOUSE_EXTRABTN1", 0x05), ("MOUSE_EXTRABTN2", 0x06)];

/// FiveM pad button names and their XInput `wButtons` bits (0x1_0000 / 0x2_0000 stand for the triggers).
pub const PAD: [(&str, u32); 16] = [
    ("LUP_INDEX", 0x0001), ("LDOWN_INDEX", 0x0002), ("LLEFT_INDEX", 0x0004), ("LRIGHT_INDEX", 0x0008), ("START_INDEX", 0x0010),
    ("SELECT_INDEX", 0x0020), ("L3_INDEX", 0x0040), ("R3_INDEX", 0x0080), ("L1_INDEX", 0x0100), ("R1_INDEX", 0x0200),
    ("RDOWN_INDEX", 0x1000), ("RRIGHT_INDEX", 0x2000), ("RLEFT_INDEX", 0x4000), ("RUP_INDEX", 0x8000), ("L2_INDEX", 0x1_0000),
    ("R2_INDEX", 0x2_0000),
];

/// A trigger counts as pressed past this (XInput's own threshold).
const TRIGGER: u8 = 30;

/// Why a key can't be read, or `None` if it can.
pub fn unreadable(k: &Key) -> Option<&'static str> {
    match k.mapper {
        Mapper::Keyboard => (!VKEYS.iter().any(|(n, _)| *n == k.name)).then_some("Windows can't tell this key apart, or has no such key"),
        Mapper::MouseButton => (!VMOUSE.iter().any(|(n, _)| *n == k.name)).then_some("Windows reports only five mouse buttons"),
        Mapper::MouseWheel => Some("the mouse wheel has no held state SixM can read yet"),
        Mapper::PadDigitalButton => (!PAD.iter().any(|(n, _)| *n == k.name)).then_some("XInput pads have no touchpad"),
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::sync::OnceLock;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(key: i32) -> i16;
    }

    /// `XINPUT_STATE`: packet number, then `XINPUT_GAMEPAD`.
    #[repr(C)]
    #[derive(Default)]
    struct State {
        packet: u32,
        buttons: u16,
        left_trigger: u8,
        right_trigger: u8,
        thumbs: [i16; 4],
    }

    type GetState = unsafe extern "system" fn(u32, *mut State) -> u32;

    fn xinput() -> Option<GetState> {
        static F: OnceLock<Option<usize>> = OnceLock::new();
        let f = *F.get_or_init(|| {
            let name: Vec<u16> = "xinput1_4.dll".encode_utf16().chain(Some(0)).collect();
            // SAFETY: a system DLL by name; the handle stays loaded for the life of the process.
            let lib = unsafe { LoadLibraryW(name.as_ptr()) };
            if lib.is_null() {
                return None;
            }
            // SAFETY: a NUL-terminated export name of the module just loaded.
            unsafe { GetProcAddress(lib, b"XInputGetState\0".as_ptr()) }.map(|p| p as usize)
        });
        // SAFETY: XInputGetState's documented signature.
        f.map(|p| unsafe { std::mem::transmute::<usize, GetState>(p) })
    }

    pub fn foreground() -> bool {
        // SAFETY: plain window queries.
        unsafe {
            let w = GetForegroundWindow();
            if w.is_null() {
                return false;
            }
            let mut pid = 0;
            GetWindowThreadProcessId(w, &mut pid);
            pid == GetCurrentProcessId()
        }
    }

    pub fn vk_down(vk: i32) -> bool {
        // SAFETY: a plain key-state query.
        unsafe { GetAsyncKeyState(vk) < 0 }
    }

    /// Every connected pad's buttons, OR-ed (triggers as 0x1_0000 and 0x2_0000).
    pub fn pad_bits() -> u32 {
        let Some(get) = xinput() else { return 0 };
        let mut bits = 0;
        for slot in 0..4 {
            let mut s = State::default();
            // SAFETY: a slot number and our own state struct, as XInputGetState takes them.
            if unsafe { get(slot, &mut s) } == 0 {
                bits |= u32::from(s.buttons);
                if s.left_trigger > TRIGGER {
                    bits |= 0x1_0000;
                }
                if s.right_trigger > TRIGGER {
                    bits |= 0x2_0000;
                }
            }
        }
        bits
    }
}

#[cfg(not(windows))]
mod win {
    pub fn foreground() -> bool {
        false
    }
    pub fn vk_down(_vk: i32) -> bool {
        false
    }
    pub fn pad_bits() -> u32 {
        0
    }
}

pub use win::{foreground, pad_bits, vk_down};

/// Every key and mouse button held now.
pub fn held_vks() -> Vec<i32> {
    // 0x10-0x12 are Shift, Ctrl and Alt without a side; the sided ones follow at 0xA0.
    (1..0xFF).filter(|vk| !(0x10..=0x12).contains(vk) && vk_down(*vk)).collect()
}

/// Whether `k` is held now: false while the game isn't in front or the menu has the keys.
pub fn key_down(k: &Key, pad: u32) -> Result<bool, String> {
    if let Some(why) = unreadable(k) {
        return Err(why.to_string());
    }
    // SixM v0.5: nor while a browser UI page or the text box has the keyboard.
    if BLOCKED.load(Relaxed) || crate::overlay::typing() || crate::sixm::nui::BLOCKS_INPUT.load(Relaxed) || !foreground() {
        return Ok(false);
    }
    Ok(match k.mapper {
        Mapper::Keyboard => VKEYS.iter().find(|(n, _)| *n == k.name).is_some_and(|(_, vk)| vk_down(*vk)),
        Mapper::MouseButton => VMOUSE.iter().find(|(n, _)| *n == k.name).is_some_and(|(_, vk)| vk_down(*vk)),
        Mapper::PadDigitalButton => PAD.iter().find(|(n, _)| *n == k.name).is_some_and(|(_, b)| pad & b != 0),
        Mapper::MouseWheel => false,
    })
}

/// The key that answers a panel of SixM's: it stops SixM from taking the player back to a lost server, and confirms a
/// moderator's warning. Backspace, or View on a controller: the panels name both (`overlay::rejoin::HINT`,
/// `overlay::warning::HINT`), and never show together.
pub fn panel_key_down() -> bool {
    let key = |mapper, name: &str| Key { mapper, name: name.to_string() };
    key_down(&key(Mapper::Keyboard, "BACK"), 0) == Ok(true) || key_down(&key(Mapper::PadDigitalButton, "SELECT_INDEX"), pad_bits()) == Ok(true)
}

/// Whether Shift+F8 is held, which opens the player's console: also outside the world, and while a browser page has the
/// keyboard.
pub fn console_down() -> bool {
    !crate::overlay::typing() && foreground() && vk_down(0x77) && vk_down(0x10)
}

/// Everything that can be bound, held now (for capturing a new binding): keyboard and mouse, or pad.
pub fn held(pad_device: bool) -> Vec<Key> {
    if !foreground() {
        return Vec::new();
    }
    if pad_device {
        let bits = pad_bits();
        PAD.iter().filter(|(_, b)| bits & b != 0).map(|(n, _)| Key { mapper: Mapper::PadDigitalButton, name: (*n).to_string() }).collect()
    } else {
        VKEYS
            .iter()
            .filter(|(_, vk)| vk_down(*vk))
            .map(|(n, _)| Key { mapper: Mapper::Keyboard, name: (*n).to_string() })
            // The left button is how a mouse player clicks around; it can't start a capture by accident.
            .chain(VMOUSE.iter().skip(1).filter(|(_, vk)| vk_down(*vk)).map(|(n, _)| Key { mapper: Mapper::MouseButton, name: (*n).to_string() }))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_lua_client::keys;

    #[test]
    fn every_windows_name_is_a_fivem_name_and_the_rest_say_why() {
        for (n, _) in VKEYS {
            assert!(keys::key(Mapper::Keyboard, n).is_some_and(|k| k.name == n), "{n}");
        }
        for (n, _) in VMOUSE {
            assert!(keys::key(Mapper::MouseButton, n).is_some(), "{n}");
        }
        for (n, _) in PAD {
            assert!(keys::key(Mapper::PadDigitalButton, n).is_some(), "{n}");
        }
        let unread: Vec<&str> = keys::KEYBOARD.iter().filter(|n| keys::key(Mapper::Keyboard, n).is_some_and(|k| unreadable(&k).is_some())).copied().collect();
        assert_eq!(unread, ["NUMPADEQUALS", "NUMPADENTER", "RAGE_EXTRA1", "RAGE_EXTRA2", "RAGE_EXTRA3", "RAGE_EXTRA4", "CHATPAD_GREEN_SHIFT", "CHATPAD_ORANGE_SHIFT"]);
        assert!(unreadable(&keys::key(Mapper::MouseWheel, "IOM_WHEEL_UP").unwrap()).is_some());
    }
}
