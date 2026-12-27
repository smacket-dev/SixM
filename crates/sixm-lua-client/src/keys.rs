//! Key mappings (`RegisterKeyMapping`): commands that resources bind to a default key, which the player can
//! rebind in SixM's settings, saved on the player's PC.
//!
//! Written from FiveM's public documentation (the "using the new console key bindings" cookbook article and
//! docs.fivem.net's input mapper parameter ids):
//!
//! - `RegisterKeyMapping(command, description, mapper, key)`: pressing the key runs `command`; a command
//!   that starts with `+` runs its `-` twin when the key is let go, so `+handsup` / `-handsup` act while
//!   the key is held.
//! - Mappers are input devices: `keyboard`, `mouse_button`, `mouse_wheel` (keyboard and mouse, one binding)
//!   and `pad_digitalbutton` / `pad_digitalbuttonany` (a controller, a second binding). Key names are
//!   FiveM's (`E`, `F5`, `LSHIFT`, `MOUSE_LEFT`, `IOM_WHEEL_UP`, `RDOWN_INDEX`...), any case.
//! - A command keeps one binding per device. The player's choice wins over the resource's default, is kept
//!   when the resource restarts or changes its default, and is saved per resource and command.
//! - Two commands may share a key: both run (the settings list shows the clash).
//!
//! The player's own console binds (`bind`, `rbind`, `unbind`) are kept in the same file ([`Keys::bind`]). Only the
//! player makes them: no script function leads here.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use crate::host::{Key, Mapper};

/// FiveM's `KEYBOARD` parameter names (docs.fivem.net), in its order.
pub const KEYBOARD: [&str; 135] = [
    "BACK", "TAB", "RETURN", "PAUSE", "CAPITAL", "ESCAPE", "SPACE", "PAGEUP", "PRIOR", "PAGEDOWN", "NEXT", "END", "HOME", "LEFT", "UP",
    "RIGHT", "DOWN", "SYSRQ", "SNAPSHOT", "INSERT", "DELETE", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "A", "B", "C", "D",
    "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z", "LWIN", "RWIN",
    "APPS", "NUMPAD0", "NUMPAD1", "NUMPAD2", "NUMPAD3", "NUMPAD4", "NUMPAD5", "NUMPAD6", "NUMPAD7", "NUMPAD8", "NUMPAD9", "MULTIPLY",
    "ADD", "SUBTRACT", "DECIMAL", "DIVIDE", "NUMPADEQUALS", "NUMPADENTER", "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10",
    "F11", "F12", "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24", "NUMLOCK", "SCROLL", "LSHIFT",
    "RSHIFT", "LCONTROL", "RCONTROL", "LMENU", "RMENU", "OEM_1", "SEMICOLON", "EQUALS", "PLUS", "COMMA", "MINUS", "PERIOD", "SLASH",
    "OEM_2", "OEM_3", "GRAVE", "LBRACKET", "OEM_4", "OEM_5", "BACKSLASH", "OEM_6", "RBRACKET", "APOSTROPHE", "OEM_7", "OEM_102",
    "RAGE_EXTRA1", "RAGE_EXTRA2", "RAGE_EXTRA3", "RAGE_EXTRA4", "CHATPAD_GREEN_SHIFT", "CHATPAD_ORANGE_SHIFT",
];

/// FiveM's `MOUSE_BUTTON` parameter names.
pub const MOUSE_BUTTONS: [&str; 10] = [
    "MOUSE_LEFT", "MOUSE_RIGHT", "MOUSE_MIDDLE", "MOUSE_EXTRABTN1", "MOUSE_EXTRABTN2", "MOUSE_EXTRABTN3", "MOUSE_EXTRABTN4",
    "MOUSE_EXTRABTN5", "IOM_WHEEL_UP", "IOM_WHEEL_DOWN",
];

/// FiveM's `MOUSE_WHEEL` parameter names.
pub const MOUSE_WHEEL: [&str; 2] = ["IOM_WHEEL_UP", "IOM_WHEEL_DOWN"];

/// FiveM's `PAD_DIGITALBUTTON` parameter names.
pub const PAD_BUTTONS: [&str; 17] = [
    "L1_INDEX", "R1_INDEX", "L2_INDEX", "R2_INDEX", "L3_INDEX", "R3_INDEX", "LUP_INDEX", "LRIGHT_INDEX", "LDOWN_INDEX", "LLEFT_INDEX",
    "RUP_INDEX", "RRIGHT_INDEX", "RDOWN_INDEX", "RLEFT_INDEX", "SELECT_INDEX", "START_INDEX", "TOUCH_INDEX",
];

/// Which binding of a command a mapper fills: keyboard and mouse share one, a controller has its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Device {
    KeyboardMouse,
    Pad,
}

impl Device {
    pub fn of(m: Mapper) -> Device {
        match m {
            Mapper::PadDigitalButton => Device::Pad,
            _ => Device::KeyboardMouse,
        }
    }
    fn tag(self) -> &'static str {
        match self {
            Device::KeyboardMouse => "kbm",
            Device::Pad => "pad",
        }
    }
    fn from_tag(s: &str) -> Option<Device> {
        match s {
            "kbm" => Some(Device::KeyboardMouse),
            "pad" => Some(Device::Pad),
            _ => None,
        }
    }
}

/// A mapper name as FiveM takes it (any case).
pub fn mapper(name: &str) -> Option<Mapper> {
    Some(match name.trim().to_ascii_uppercase().as_str() {
        "KEYBOARD" => Mapper::Keyboard,
        "MOUSE_BUTTON" | "MOUSE_BUTTONANY" => Mapper::MouseButton,
        "MOUSE_WHEEL" => Mapper::MouseWheel,
        "PAD_DIGITALBUTTON" | "PAD_DIGITALBUTTONANY" => Mapper::PadDigitalButton,
        _ => return None,
    })
}

/// A key name for `m`, checked against FiveM's list and made canonical (uppercase; `PRIOR` is `PAGEUP`...).
/// A mouse wheel name under `MOUSE_BUTTON` moves to the `MOUSE_WHEEL` mapper.
pub fn key(m: Mapper, name: &str) -> Option<Key> {
    let n = name.trim().to_ascii_uppercase();
    let list: &[&str] = match m {
        Mapper::Keyboard => &KEYBOARD,
        Mapper::MouseButton => &MOUSE_BUTTONS,
        Mapper::MouseWheel => &MOUSE_WHEEL,
        Mapper::PadDigitalButton => &PAD_BUTTONS,
    };
    if !list.contains(&n.as_str()) {
        return None;
    }
    let n = match n.as_str() {
        "PRIOR" => "PAGEUP",
        "NEXT" => "PAGEDOWN",
        "SNAPSHOT" => "SYSRQ",
        "OEM_1" => "SEMICOLON",
        "PLUS" => "EQUALS",
        "OEM_2" => "SLASH",
        "OEM_3" => "GRAVE",
        "OEM_4" => "LBRACKET",
        "OEM_5" => "BACKSLASH",
        "OEM_6" => "RBRACKET",
        "OEM_7" => "APOSTROPHE",
        n => n,
    }
    .to_string();
    let m = if m == Mapper::MouseButton && n.starts_with("IOM_WHEEL") { Mapper::MouseWheel } else { m };
    Some(Key { mapper: m, name: n })
}

/// A key's name as a player reads it: `E`, `F5`, `Left Shift`, `Mouse 4`, `Wheel up`, `A button`...
pub fn label(k: &Key) -> String {
    let n = k.name.as_str();
    let s = match n {
        "BACK" => "Backspace",
        "RETURN" => "Enter",
        "CAPITAL" => "Caps Lock",
        "ESCAPE" => "Esc",
        "PAGEUP" => "Page Up",
        "PAGEDOWN" => "Page Down",
        "SYSRQ" => "Print Screen",
        "LSHIFT" => "Left Shift",
        "RSHIFT" => "Right Shift",
        "LCONTROL" => "Left Ctrl",
        "RCONTROL" => "Right Ctrl",
        "LMENU" => "Left Alt",
        "RMENU" => "Right Alt",
        "LWIN" => "Left Windows",
        "RWIN" => "Right Windows",
        "APPS" => "Menu",
        "MULTIPLY" => "Num *",
        "ADD" => "Num +",
        "SUBTRACT" => "Num -",
        "DECIMAL" => "Num .",
        "DIVIDE" => "Num /",
        "NUMPADEQUALS" => "Num =",
        "NUMPADENTER" => "Num Enter",
        "SEMICOLON" => ";",
        "EQUALS" => "=",
        "COMMA" => ",",
        "MINUS" => "-",
        "PERIOD" => ".",
        "SLASH" => "/",
        "GRAVE" => "`",
        "LBRACKET" => "[",
        "RBRACKET" => "]",
        "BACKSLASH" => "\\",
        "APOSTROPHE" => "'",
        "MOUSE_LEFT" => "Left mouse",
        "MOUSE_RIGHT" => "Right mouse",
        "MOUSE_MIDDLE" => "Middle mouse",
        "IOM_WHEEL_UP" => "Wheel up",
        "IOM_WHEEL_DOWN" => "Wheel down",
        "L1_INDEX" => "LB",
        "R1_INDEX" => "RB",
        "L2_INDEX" => "LT",
        "R2_INDEX" => "RT",
        "L3_INDEX" => "Left stick",
        "R3_INDEX" => "Right stick",
        "LUP_INDEX" => "D-pad up",
        "LRIGHT_INDEX" => "D-pad right",
        "LDOWN_INDEX" => "D-pad down",
        "LLEFT_INDEX" => "D-pad left",
        "RUP_INDEX" => "Y button",
        "RRIGHT_INDEX" => "B button",
        "RDOWN_INDEX" => "A button",
        "RLEFT_INDEX" => "X button",
        "SELECT_INDEX" => "Back button",
        "START_INDEX" => "Start button",
        "TOUCH_INDEX" => "Touchpad",
        _ => {
            if let Some(d) = n.strip_prefix("NUMPAD") {
                return format!("Num {d}");
            }
            if let Some(d) = n.strip_prefix("MOUSE_EXTRABTN") {
                return format!("Mouse {}", d.parse::<u8>().map_or(4, |d| d + 3));
            }
            let mut c = n.chars();
            return match c.next() {
                Some(f) if n.len() > 3 && !n.starts_with('F') => f.to_string() + &c.as_str().to_ascii_lowercase().replace('_', " "),
                _ => n.to_string(),
            };
        }
    };
    s.to_string()
}

/// The `~INPUT_xxxxxxxx~` code FiveM's text uses for a mapped command: `GetHashKey(command) | 0x80000000`.
pub fn input_hash(command: &str) -> u32 {
    (crate::hash_key(command.as_bytes()) as u32) | 0x8000_0000
}

/// One registered mapping and what the player has made of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyMapping {
    pub resource: String,
    pub command: String,
    pub description: String,
    pub device: Device,
    /// The resource's default (`None`: registered with an empty key).
    pub default: Option<Key>,
    /// The key in use now: the player's choice, else the default.
    pub key: Option<Key>,
    /// The player changed it.
    pub custom: bool,
    /// Other commands on the same key (`resource/command`).
    pub clashes: Vec<String>,
}

/// What the player does to a mapping in the settings list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rebind {
    To(Key),
    /// No key at all.
    Clear,
    /// Back to the resource's default.
    Default,
}

type Id = (String, String, Device);

/// A key the player bound to console commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bind {
    /// `rbind`: works only while this resource runs.
    pub resource: Option<String>,
    pub key: Key,
    pub command: String,
}

/// How a console bind's line starts in the file; no resource can be called this. SixM before 0.0.93 skips such lines.
const BIND_LINE: &str = "!bind";
/// Most console binds, and the longest command line of one.
pub const MAX_BINDS: usize = 256;
pub const MAX_BIND_COMMAND: usize = 500;

/// Every mapping of running resources, the player's saved choices, and which keys were down last tick.
#[derive(Default)]
pub struct Keys {
    /// Registered: (resource, command, device) -> (description, default).
    registered: BTreeMap<Id, (String, Option<Key>)>,
    /// The player's choices, also for resources not running now. `None` = unbound on purpose.
    saved: BTreeMap<Id, Option<Key>>,
    path: Option<PathBuf>,
    /// Mappings whose key was down at the last poll.
    down: BTreeSet<Id>,
    /// The player's console binds, and those whose key was down at the last [`Keys::poll_binds`].
    binds: Vec<Bind>,
    binds_down: Vec<Bind>,
    pub(crate) log: Vec<String>,
}

/// Mappings one resource may register (FiveM sets no number; this keeps a runaway loop in check).
pub const MAX_PER_RESOURCE: usize = 256;

impl Keys {
    /// Loads the player's choices from `path` (tab-separated lines: resource, command, device, mapper, key;
    /// `-` for no key). A missing or unreadable file is an empty one.
    pub fn load(&mut self, path: PathBuf) {
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                let f: Vec<&str> = line.split('\t').collect();
                let [res, cmd, dev, m, k] = f.as_slice() else { continue };
                if *res == BIND_LINE {
                    let resource = (*cmd != "*").then(|| cmd.to_string());
                    if let Some(key) = mapper(dev).and_then(|d| key(d, m)) {
                        let _ = self.put_bind(Bind { resource, key, command: k.to_string() });
                    }
                    continue;
                }
                let Some(dev) = Device::from_tag(dev) else { continue };
                let none = *k == "-";
                let k = if none { None } else { mapper(m).and_then(|m| key(m, k)).filter(|k| Device::of(k.mapper) == dev) };
                if k.is_some() || none {
                    self.saved.insert((res.to_string(), cmd.to_string(), dev), k);
                }
            }
        }
        self.path = Some(path);
    }

    fn save(&mut self) {
        let Some(path) = &self.path else { return };
        let mut out = String::new();
        for ((res, cmd, dev), k) in &self.saved {
            let (m, n) = k.as_ref().map_or(("-", "-"), |k| (k.mapper.name(), k.name.as_str()));
            out.push_str(&format!("{res}\t{cmd}\t{}\t{m}\t{n}\n", dev.tag()));
        }
        for b in &self.binds {
            out.push_str(&format!("{BIND_LINE}\t{}\t{}\t{}\t{}\n", b.resource.as_deref().unwrap_or("*"), b.key.mapper.name(), b.key.name, b.command));
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = std::fs::write(path, out) {
            self.log.push(format!("key bindings: couldn't save {}: {e}", path.display()));
        }
    }

    /// `RegisterKeyMapping` for `resource`. Errors are for the script's log.
    pub fn register(&mut self, resource: &str, command: &str, description: &str, mapper_name: &str, key_name: &str) -> Result<(), String> {
        let command = command.trim();
        if command.is_empty() || command.contains(char::is_whitespace) || command.len() > 64 {
            return Err(format!("RegisterKeyMapping: {command:?} is not a command name"));
        }
        let m = mapper(mapper_name).ok_or_else(|| format!("RegisterKeyMapping {command}: unknown input mapper {mapper_name:?} (keyboard, mouse_button, mouse_wheel, pad_digitalbutton)"))?;
        let default = if key_name.trim().is_empty() {
            None
        } else {
            Some(key(m, key_name).ok_or_else(|| format!("RegisterKeyMapping {command}: {key_name:?} is not a {} key name", m.name()))?)
        };
        let id = (resource.to_string(), command.to_string(), Device::of(m));
        if !self.registered.contains_key(&id) && self.registered.keys().filter(|(r, ..)| r == resource).count() >= MAX_PER_RESOURCE {
            return Err(format!("RegisterKeyMapping {command}: a resource may map at most {MAX_PER_RESOURCE} commands"));
        }
        let description: String = description.chars().filter(|c| !c.is_control()).take(96).collect();
        self.registered.insert(id, (description, default));
        Ok(())
    }

    /// A resource stopped: its mappings go (the player's choices stay saved).
    pub fn forget(&mut self, resource: &str) {
        self.registered.retain(|(r, ..), _| r != resource);
        self.down.retain(|(r, ..)| r != resource);
    }

    fn key_of(&self, id: &Id) -> Option<Key> {
        match self.saved.get(id) {
            Some(k) => k.clone(),
            None => self.registered.get(id).and_then(|(_, d)| d.clone()),
        }
    }

    /// Every mapping of running resources, by resource and command.
    pub fn list(&self) -> Vec<KeyMapping> {
        let keys: Vec<(Id, Option<Key>)> = self.registered.keys().map(|id| (id.clone(), self.key_of(id))).collect();
        keys.iter()
            .map(|(id, k)| {
                let (description, default) = self.registered[id].clone();
                let clashes = keys
                    .iter()
                    .filter(|(o, ok)| o != id && k.is_some() && ok == k)
                    .map(|((r, c, _), _)| format!("{r}/{c}"))
                    .chain(self.binds.iter().filter(|b| Some(&b.key) == k.as_ref()).map(|b| format!("your bind: {}", b.command.chars().take(40).collect::<String>())))
                    .collect();
                KeyMapping { resource: id.0.clone(), command: id.1.clone(), description, device: id.2, default, key: k.clone(), custom: self.saved.contains_key(id), clashes }
            })
            .collect()
    }

    /// The player's change to a mapping (it needn't be registered now). Saved at once.
    pub fn rebind(&mut self, resource: &str, command: &str, device: Device, to: Rebind) -> Result<(), String> {
        let id = (resource.to_string(), command.to_string(), device);
        match to {
            Rebind::To(k) => {
                if Device::of(k.mapper) != device {
                    return Err(format!("{} is not a {} key", k.name, if device == Device::Pad { "controller" } else { "keyboard or mouse" }));
                }
                self.saved.insert(id, Some(k));
            }
            Rebind::Clear => {
                self.saved.insert(id, None);
            }
            Rebind::Default => {
                self.saved.remove(&id);
            }
        }
        self.save();
        Ok(())
    }

    fn put_bind(&mut self, b: Bind) -> Result<(), String> {
        let plain = |s: &str| !s.trim().is_empty() && !s.chars().any(char::is_control);
        if !plain(&b.command) || b.command.len() > MAX_BIND_COMMAND {
            return Err(format!("a bind needs a command of up to {MAX_BIND_COMMAND} characters"));
        }
        if b.resource.as_deref().is_some_and(|r| !plain(r) || r.len() > 64 || r == "*") {
            return Err("that is no resource name".into());
        }
        if let Some(old) = self.binds.iter_mut().find(|o| o.key == b.key && o.resource == b.resource) {
            *old = b;
            return Ok(());
        }
        if self.binds.len() >= MAX_BINDS {
            return Err(format!("there are {MAX_BINDS} binds already; unbind one first"));
        }
        self.binds.push(b);
        Ok(())
    }

    /// The player's `bind` or `rbind`, instead of what the key had there. Saved at once.
    pub fn bind(&mut self, b: Bind) -> Result<(), String> {
        self.put_bind(b)?;
        self.save();
        Ok(())
    }

    /// The player's `unbind`: how many binds of the key went. Saved at once.
    pub fn unbind(&mut self, key: &Key) -> usize {
        let before = self.binds.len();
        self.binds.retain(|b| b.key != *key);
        let gone = before - self.binds.len();
        if gone > 0 {
            self.save();
        }
        gone
    }

    pub fn binds(&self) -> &[Bind] {
        &self.binds
    }

    /// Reads the keys of the player's binds and returns the command lines to run: presses, and `-command` when the key
    /// of a `+command` is let go. `runs` says whether a resource is running (for `rbind`).
    pub fn poll_binds(&mut self, mut down: impl FnMut(&Key) -> bool, runs: impl Fn(&str) -> bool) -> Vec<String> {
        if self.binds.is_empty() && self.binds_down.is_empty() {
            return Vec::new();
        }
        let now: Vec<Bind> = self.binds.iter().filter(|b| b.resource.as_deref().is_none_or(&runs) && down(&b.key)).cloned().collect();
        let was = std::mem::replace(&mut self.binds_down, now);
        let released = was.iter().filter(|b| !self.binds_down.contains(b)).filter_map(|b| b.command.strip_prefix('+').map(|c| format!("-{c}")));
        let pressed = self.binds_down.iter().filter(|b| !was.contains(b)).map(|b| b.command.clone());
        released.chain(pressed).collect()
    }

    /// The label of the key bound to the command whose [`input_hash`] is `hash`, for `~INPUT_xxxxxxxx~`.
    pub fn label_for_hash(&self, hash: u32) -> Option<String> {
        let mut ids: Vec<&Id> = self.registered.keys().filter(|(_, c, _)| input_hash(c) == hash).collect();
        ids.sort_by_key(|(_, _, d)| *d);
        ids.into_iter().find_map(|id| self.key_of(id)).map(|k| label(&k))
    }

    /// Reads every bound key through `down` and returns the commands to run, in order: presses, and the
    /// `-` twins of `+` commands whose key was let go. A key `down` can't read (`Err`) counts as up; its
    /// reason is logged once per key.
    pub fn poll(&mut self, mut down: impl FnMut(&Key) -> Result<bool, String>, said: &mut BTreeSet<String>) -> Vec<(String, String)> {
        let mut run = Vec::new();
        let ids: Vec<Id> = self.registered.keys().cloned().collect();
        let mut cache: BTreeMap<Key, bool> = BTreeMap::new();
        for id in ids {
            let held = match self.key_of(&id) {
                Some(k) => match cache.get(&k) {
                    Some(v) => *v,
                    None => {
                        let v = match down(&k) {
                            Ok(v) => v,
                            Err(why) => {
                                if said.insert(format!("{}:{}", k.mapper.name(), k.name)) {
                                    self.log.push(format!("key mappings: {} {} can't be read in this game ({why}); /{} has no key", k.mapper.name(), k.name, id.1));
                                }
                                false
                            }
                        };
                        cache.insert(k, v);
                        v
                    }
                },
                None => false,
            };
            let was = self.down.contains(&id);
            if held && !was {
                self.down.insert(id.clone());
                run.push((id.0.clone(), id.1.clone()));
            } else if !held && was {
                self.down.remove(&id);
                if let Some(rest) = id.1.strip_prefix('+') {
                    run.push((id.0.clone(), format!("-{rest}")));
                }
            }
        }
        run
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(m: Mapper, n: &str) -> Key {
        key(m, n).unwrap()
    }

    #[test]
    fn names_are_fivems_any_case_and_canonical() {
        assert_eq!(key(Mapper::Keyboard, "e"), Some(Key { mapper: Mapper::Keyboard, name: "E".into() }));
        assert_eq!(k(Mapper::Keyboard, "prior").name, "PAGEUP");
        assert_eq!(key(Mapper::Keyboard, "MOUSE_LEFT"), None);
        assert_eq!(k(Mapper::MouseButton, "iom_wheel_up").mapper, Mapper::MouseWheel);
        assert_eq!(mapper("pad_digitalbuttonany"), Some(Mapper::PadDigitalButton));
        assert_eq!(mapper("joystick_button"), None);
        assert_eq!(label(&k(Mapper::Keyboard, "LSHIFT")), "Left Shift");
        assert_eq!(label(&k(Mapper::Keyboard, "NUMPAD4")), "Num 4");
        assert_eq!(label(&k(Mapper::Keyboard, "F5")), "F5");
        assert_eq!(label(&k(Mapper::Keyboard, "NUMLOCK")), "Numlock");
        assert_eq!(label(&k(Mapper::MouseButton, "MOUSE_EXTRABTN1")), "Mouse 4");
        assert_eq!(label(&k(Mapper::PadDigitalButton, "RDOWN_INDEX")), "A button");
        assert_eq!(KEYBOARD.len(), 135);
    }

    #[test]
    fn plus_commands_release_with_their_minus_twin_and_choices_persist() {
        let dir = std::env::temp_dir().join(format!("sixm-keys-{}", std::process::id()));
        let path = dir.join("bindings.tsv");
        let _ = std::fs::remove_file(&path);
        let mut keys = Keys::default();
        keys.load(path.clone());
        keys.register("hands", "+handsup", "Hands up", "keyboard", "i").unwrap();
        keys.register("hands", "wave", "Wave", "keyboard", "i").unwrap();
        keys.register("hands", "wave", "Wave", "pad_digitalbuttonany", "LUP_INDEX").unwrap();
        assert!(keys.register("hands", "bad", "", "keyboard", "MOUSE_LEFT").is_err());
        let list = keys.list();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].clashes, ["hands/wave"]);
        let mut said = BTreeSet::new();
        let held = |names: &'static [&'static str]| move |k: &Key| Ok(names.contains(&k.name.as_str()));
        assert_eq!(keys.poll(held(&["I"]), &mut said), [("hands".to_string(), "+handsup".to_string()), ("hands".into(), "wave".into())]);
        assert!(keys.poll(held(&["I"]), &mut said).is_empty());
        assert_eq!(keys.poll(held(&[]), &mut said), [("hands".to_string(), "-handsup".to_string())]);
        // The player moves hands up to H; it's saved and survives a restart with another default.
        keys.rebind("hands", "+handsup", Device::KeyboardMouse, Rebind::To(k(Mapper::Keyboard, "h"))).unwrap();
        assert!(keys.rebind("hands", "+handsup", Device::KeyboardMouse, Rebind::To(k(Mapper::PadDigitalButton, "L1_INDEX"))).is_err());
        keys.rebind("hands", "wave", Device::Pad, Rebind::Clear).unwrap();
        let mut again = Keys::default();
        again.load(path.clone());
        again.register("hands", "+handsup", "Hands up", "keyboard", "j").unwrap();
        again.register("hands", "wave", "Wave", "pad_digitalbutton", "LUP_INDEX").unwrap();
        let l = again.list();
        assert_eq!((l[0].key.as_ref().unwrap().name.as_str(), l[0].custom), ("H", true));
        assert_eq!((l[1].key.clone(), l[1].custom), (None, true));
        assert_eq!(again.label_for_hash(input_hash("+handsup")).as_deref(), Some("H"));
        again.rebind("hands", "+handsup", Device::KeyboardMouse, Rebind::Default).unwrap();
        assert_eq!(again.list()[0].key.as_ref().unwrap().name, "J");
        // Keys the game can't read count as up and are logged once.
        again.forget("hands");
        assert!(again.list().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn console_binds_share_the_file_and_run_whole_lines() {
        let dir = std::env::temp_dir().join(format!("sixm-binds-{}", std::process::id()));
        let path = dir.join("bindings.tsv");
        let _ = std::fs::remove_file(&path);
        let mut keys = Keys::default();
        keys.load(path.clone());
        let bind = |resource: Option<&str>, name: &str, command: &str| Bind { resource: resource.map(str::to_string), key: k(Mapper::Keyboard, name), command: command.into() };
        keys.register("hands", "wave", "Wave", "keyboard", "i").unwrap();
        keys.rebind("hands", "wave", Device::KeyboardMouse, Rebind::To(k(Mapper::Keyboard, "f9"))).unwrap();
        keys.bind(bind(None, "f9", "say hi; wait 250; say bye")).unwrap();
        keys.bind(bind(None, "g", "+aim")).unwrap();
        keys.bind(bind(Some("race"), "g", "horn")).unwrap();
        assert_eq!(keys.list()[0].clashes, ["your bind: say hi; wait 250; say bye"]);
        // Nothing that would break the file's lines, or make a mapping out of a bind.
        for bad in ["", "  ", "a\tb", "a\nhands\twave\tkbm\tkeyboard\tX"] {
            assert!(keys.bind(bind(None, "h", bad)).is_err(), "{bad:?}");
        }
        assert!(keys.bind(bind(Some("*"), "h", "x")).is_err());
        assert!(keys.bind(bind(None, "h", &"x".repeat(MAX_BIND_COMMAND + 1))).is_err());

        let mut again = Keys::default();
        again.load(path.clone());
        assert_eq!(again.binds(), keys.binds());
        assert_eq!(again.saved, keys.saved);
        let held = |names: &'static [&'static str]| move |k: &Key| names.contains(&k.name.as_str());
        assert_eq!(again.poll_binds(held(&["F9", "G"]), |_| false), ["say hi; wait 250; say bye", "+aim"]);
        assert!(again.poll_binds(held(&["F9", "G"]), |_| false).is_empty());
        assert_eq!(again.poll_binds(held(&["F9", "G"]), |r| r == "race"), ["horn"], "the resource started");
        assert_eq!(again.poll_binds(held(&[]), |_| false), ["-aim"]);
        // A key let go because its bind went still lets go of the command.
        assert_eq!(again.poll_binds(held(&["G"]), |_| false), ["+aim"]);
        assert_eq!(again.unbind(&k(Mapper::Keyboard, "G")), 2);
        assert_eq!(again.poll_binds(held(&["G"]), |_| false), ["-aim"]);
        // Binding a key again replaces the bind.
        again.bind(bind(None, "f9", "say hey")).unwrap();
        assert_eq!(again.binds().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
