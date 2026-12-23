//! SixM v0.5: tells the player whether the server's add-on vehicles, maps and clothing are loaded (docs/sixm/addons.md).
//!
//! The game takes added files only while it starts, so the launcher puts them in place before that. This side changes
//! nothing: it compares what the server sends with the set that was in place at the start and with what the mod loader
//! says it registered.

use std::path::Path;

use sixm_assets::addons::{status, Marker, Plan, Registered, Staging, Status};
use sixm_assets::AssetManifest;

/// What the player is told: a line for the log, and one for the chat when they can do something about it.
pub fn describe(s: &Status, plan: &Plan) -> (String, Option<String>) {
    let files = |n: usize| if n == 1 { "1 add-on file".to_string() } else { format!("{n} add-on files") };
    match *s {
        Status::None => ("add-ons: none".into(), None),
        Status::NotLoaded { offered } => (
            format!("add-ons: not loaded: {} from this server", plan.summary()),
            Some(format!("This server has {} your game hasn't loaded. Turn on Server add-ons in the SixM launcher (Settings > Game) and join from there.", files(offered))),
        ),
        Status::Different { offered: 0 } => (
            "add-ons: this game started with add-ons this server doesn't have".into(),
            Some("Your game still has add-ons this server doesn't use. Close it and join from the SixM launcher to unload them.".into()),
        ),
        Status::Different { .. } => (
            "add-ons: this server's add-ons aren't the ones this game started with".into(),
            Some("This server's add-ons have changed. Close the game and join from the SixM launcher to load them.".into()),
        ),
        Status::Loaded { offered, loaded, replaced } => (
            format!("add-ons: {loaded} of {offered} files registered with the game ({replaced} in place of its own)"),
            None,
        ),
    }
}

/// Follows the status over a session.
pub struct Watch {
    at_start: Option<Marker>,
    plan: Plan,
    last: Option<Status>,
}

impl Watch {
    /// `cache` is the asset cache, `sixm-cache\assets` in the mods folder. Made once, when the game starts.
    pub fn new(cache: &Path) -> Self {
        let at_start = cache.parent().and_then(Path::parent).and_then(|mods| Staging::new(mods).staged());
        Self { at_start, plan: Plan::default(), last: None }
    }

    pub fn set(&mut self, manifest: &AssetManifest) {
        self.plan = Plan::of(manifest);
    }

    /// The log and chat lines, when the status changed.
    pub fn check(&mut self, registered: &[Registered]) -> Option<(String, Option<String>)> {
        let s = status(&self.plan, self.at_start.as_ref(), registered);
        if self.last.as_ref() == Some(&s) || (self.last.is_none() && s == Status::None) {
            return None;
        }
        let said = describe(&s, &self.plan);
        self.last = Some(s);
        Some(said)
    }
}

/// The streamed files the mod loader registered with the game (empty without the loader).
#[cfg(not(windows))]
pub fn registered() -> Vec<Registered> {
    Vec::new()
}

#[cfg(windows)]
pub fn registered() -> Vec<Registered> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleExW, GetProcAddress};

    /// The loader's documented record ("For plugins" in its README).
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Record {
        name: [u8; 256],
        hash: u32,
        code: u32,
        key: u64,
        index: u32,
        flags: u32,
    }
    const _: () = assert!(std::mem::size_of::<Record>() == 280);
    type StreamFiles = unsafe extern "C" fn(*mut Record, u32) -> u32;

    let dll: Vec<u16> = sixm_assets::addons::LOADER_DLL.encode_utf16().chain([0]).collect();
    let mut module = std::ptr::null_mut();
    // SAFETY: a 0-ended name and an out pointer to our variable. This takes a reference that is never given back, so
    // the loader's code stays mapped while we call it.
    if unsafe { GetModuleHandleExW(0, dll.as_ptr(), &mut module) } == 0 {
        return Vec::new();
    }
    // SAFETY: a module handle we hold and a 0-ended name.
    let Some(f) = (unsafe { GetProcAddress(module, c"vicerpf_stream_files".as_ptr().cast()) }) else {
        return Vec::new();
    };
    // SAFETY: the export has had this one documented signature since the version that introduced it (0.2.2).
    let f: StreamFiles = unsafe { std::mem::transmute(f) };
    let mut out = vec![Record { name: [0; 256], hash: 0, code: 0, key: 0, index: 0, flags: 0 }; sixm_assets::addons::MAX_ADDONS * 2];
    // SAFETY: room for as many records as we say; the loader may be called from any thread and fills at most that many.
    let n = unsafe { f(out.as_mut_ptr(), out.len() as u32) } as usize;
    out.truncate(n);
    out.iter()
        .map(|r| {
            let end = r.name.iter().position(|b| *b == 0).unwrap_or(r.name.len());
            Registered { name: String::from_utf8_lossy(&r.name[..end]).into_owned(), code: r.code, replaced: r.flags & 1 != 0 }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_assets::{AssetFile, AssetKind};

    #[test]
    fn the_player_hears_once_what_to_do() {
        let mods = std::env::temp_dir().join(format!("sixm-addon-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&mods);
        let cache = mods.join("sixm-cache").join("assets");
        let file = AssetFile { resource: "cars".into(), kind: AssetKind::Stream, path: "stream/banshee.zft".into(), size: 32, digest: [1; 32] };
        let m = AssetManifest { files: vec![file] };

        let mut w = Watch::new(&cache);
        assert_eq!(w.check(&[]), None, "nothing to say without add-ons");
        w.set(&m);
        let (log, chat) = w.check(&[]).unwrap();
        assert_eq!(log, "add-ons: not loaded: 1 model from this server");
        assert!(chat.unwrap().contains("1 add-on file your game hasn't loaded"));
        assert_eq!(w.check(&[]), None);

        let dir = Staging::new(&mods).folder();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(sixm_assets::addons::MARKER), format!("sixm-addons 1\nserver s\nfile {} banshee.zft\n", "01".repeat(32))).unwrap();
        let mut w = Watch::new(&cache);
        w.set(&m);
        assert!(w.check(&[]).unwrap().0.contains("0 of 1 files registered"));
        let r = [Registered { name: "banshee".into(), code: 3, replaced: true }];
        assert_eq!(w.check(&r), Some(("add-ons: 1 of 1 files registered with the game (1 in place of its own)".into(), None)));
        w.set(&AssetManifest::default());
        assert!(w.check(&r).unwrap().1.unwrap().contains("unload"));
        std::fs::remove_dir_all(&mods).unwrap();
    }
}
