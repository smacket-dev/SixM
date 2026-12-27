//! Run with cargo test -p revived --lib windows_example_pages -- --ignored --nocapture.
//! Real WebView2 and client scripts, with a temporary host window in place of the game.
use super::*;
use revived_net::proto::resource::{self, FileList};
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::*;

#[test]
#[ignore = "needs a signed-in Windows desktop and WebView2"]
fn loading_page_closes_and_hud_answers() {
    let _one = tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    struct Host(windows::Win32::Foundation::HWND, bool);
    impl Drop for Host {
        fn drop(&mut self) {
            crate::sixm::assets::READY.store(self.1, Relaxed);
            // SAFETY: this thread owns the test window.
            unsafe { let _ = DestroyWindow(self.0); }
        }
    }
    // SAFETY: use the system static class with no external pointers or callbacks.
    let window = unsafe {
        let h = CreateWindowExW(WS_EX_NOACTIVATE, windows::core::w!("STATIC"), windows::core::w!("SixM browser test"),
            WS_POPUP, -3000, -3000, 960, 540, None, None, None, None).unwrap();
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        h
    };
    let _host = Host(window, crate::sixm::assets::READY.swap(true, Relaxed));
    let mut s = Scripts::new(None);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
    let mut snap = sixm_lua_client::sixm_nui::Snapshot::default();
    let names = ["loading-example", "hud-example"];
    for name in names {
        let loading = name == names[0];
        for entry in std::fs::read_dir(root.join(name).join("html")).unwrap() {
            let file = entry.unwrap();
            snap.files.entry(name.into()).or_default().insert(format!("html/{}", file.file_name().to_string_lossy()), file.path());
        }
        snap.ui.entries.push(sixm_assets::UiEntry {
            resource: name.into(), source: sixm_assets::PageSource::File("html/index.html".into()),
            loadscreen: loading, manual_shutdown: loading,
        });
    }
    s.rt.nui_snapshot(snap);
    s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
    for name in names {
        let files = vec![("client.lua".to_string(), std::fs::read(root.join(name).join("client.lua")).unwrap())];
        let list = FileList::of(&files).encode();
        s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                s.on_link_event(&LinkEvent::Event(ev));
            }
        }
    }
    let start = Instant::now();
    let mut loaded = None;
    loop {
        // SAFETY: pump messages for the test thread while the browser creates owned windows.
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        let elapsed = start.elapsed();
        let player = (elapsed.as_secs() >= 3).then(PlayerState::default);
        let _ = s.tick(player, None, elapsed.as_micros() as u64);
        for line in s.take_log() {
            println!("{line}");
            assert!(!line.contains("couldn't open the page"), "{line}");
        }
        let (views, stats) = s.rt.with_nui(|n| (n.views(), n.stats));
        if views.iter().any(|(v, ready)| v.loadscreen && *ready) {
            loaded.get_or_insert(elapsed);
        } else if let Some(at) = loaded {
            assert!(elapsed - at >= Duration::from_millis(1900));
            if views.iter().any(|(v, ready)| v.resource == names[1] && *ready) && stats.replies > 0 {
                println!("Loading page ready at {at:?}, HUD confirmed at {elapsed:?}, {stats:?}");
                assert_eq!((stats.refused_calls, stats.timeouts), (0, 0));
                break;
            }
        }
        assert!(elapsed.as_secs() < 60, "loaded={loaded:?} views={views:?} stats={stats:?}");
        std::thread::sleep(Duration::from_millis(10));
    }
}
