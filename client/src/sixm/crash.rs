//! SixM v0.6: client crash reports, written on this PC and offered to the server only with the player's consent
//! (`crash_reports = "ask"` by default; see `sixm_lua_client::captures`).
//!
//! - A Rust panic on any SixM thread writes `sixm-crash-reports/client-<time>-panic.txt` next to the DLL: the
//!   message, its place in SixM's source, the thread and a backtrace.
//! - On Windows, a fault nobody handles (an access violation in the game or in SixM) writes
//!   `client-<time>-fault.txt`: the exception code, and the module and offset it happened in (the module's file
//!   name only), before the game's own handling goes on.
//!
//! Every report ends with the last [`sixm_crash::BREADCRUMBS`] lines of SixM's log (joins, resource starts and
//! stops, script errors, uploads): the recent actions that led up to it.
//!
//! Every report goes through `sixm_crash::redact_strict` before it is written: no file paths, IP addresses,
//! identifiers, tokens or e-mail addresses. Only the newest [`KEEP`] are kept.

use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

/// Reports kept on this PC.
pub const KEEP: usize = 10;
/// The folder next to the DLL.
pub const DIR: &str = "sixm-crash-reports";

static REPORTS: OnceLock<(sixm_crash::Reports, Instant)> = OnceLock::new();

/// The report folder, once [`install`] ran.
pub fn reports() -> Option<sixm_crash::Reports> {
    REPORTS.get().map(|(r, _)| r.clone())
}

/// Starts writing reports into `dir`/[`DIR`]. Returns a line for the log.
pub fn install(dir: &Path, version: &'static str) -> String {
    let folder = sixm_crash::Reports::new(dir.join(DIR), KEEP);
    if REPORTS.set((folder, Instant::now())).is_err() {
        return "crash reports: already on".into();
    }
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = sixm_crash::panic_message(info.payload());
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        if let Some((r, started)) = REPORTS.get() {
            let body = format!(
                "kind: panic\nthread: {thread}\nplace: {place}\nuptime: {} s\nmessage: {message}\n\nbacktrace:\n{}",
                started.elapsed().as_secs(),
                std::backtrace::Backtrace::force_capture()
            );
            let _ = r.write("client", version, "panic", &body);
        }
        previous(info);
    }));
    #[cfg(windows)]
    win::install(version);
    let pending = reports().map_or(0, |r| r.pending().len());
    format!("crash reports: kept in {DIR} next to the DLL ({pending} not sent yet)")
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::OnceLock;

    use windows_sys::Win32::Foundation::HMODULE;
    use windows_sys::Win32::System::Diagnostics::Debug::{SetUnhandledExceptionFilter, EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER};
    use windows_sys::Win32::System::LibraryLoader::{GetModuleFileNameW, GetModuleHandleExW};

    const FROM_ADDRESS: u32 = 0x4; // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
    const UNCHANGED_REFCOUNT: u32 = 0x2; // GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT
    const CONTINUE_SEARCH: i32 = 0; // EXCEPTION_CONTINUE_SEARCH

    static PREVIOUS: AtomicUsize = AtomicUsize::new(0);
    static VERSION: OnceLock<&'static str> = OnceLock::new();
    static WRITING: AtomicUsize = AtomicUsize::new(0);

    pub fn install(version: &'static str) {
        let _ = VERSION.set(version);
        // SAFETY: installs a process-wide filter; `filter` matches LPTOP_LEVEL_EXCEPTION_FILTER and stays valid
        // for the life of the process (the DLL is never unloaded while the game runs).
        let previous: LPTOP_LEVEL_EXCEPTION_FILTER = unsafe { SetUnhandledExceptionFilter(Some(filter)) };
        PREVIOUS.store(previous.map_or(0, |f| f as usize), Ordering::SeqCst);
    }

    /// The module `addr` is in: its file name (never the folder) and the offset into it.
    fn module_of(addr: usize) -> (String, usize) {
        let mut m: HMODULE = std::ptr::null_mut();
        // SAFETY: with FROM_ADDRESS the second argument is an address inside a module, read only; UNCHANGED_REFCOUNT
        // takes no reference, so nothing needs freeing. `m` is a valid out-pointer.
        let ok = unsafe { GetModuleHandleExW(FROM_ADDRESS | UNCHANGED_REFCOUNT, addr as *const u16, &mut m) };
        if ok == 0 || m.is_null() {
            return ("<unknown module>".into(), addr);
        }
        let mut buf = [0u16; 520];
        // SAFETY: `buf` is a writable buffer of the length given.
        let n = unsafe { GetModuleFileNameW(m, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let path = String::from_utf16_lossy(&buf[..n.min(buf.len())]);
        let name = path.rsplit(['\\', '/']).next().unwrap_or("").to_string();
        (name, addr.wrapping_sub(m as usize))
    }

    fn code_name(code: u32) -> &'static str {
        match code {
            0xC000_0005 => "access violation",
            0xC000_001D => "illegal instruction",
            0xC000_0094 => "integer divide by zero",
            0xC000_00FD => "stack overflow",
            0xC000_0409 => "stack buffer overrun",
            0x8000_0003 => "breakpoint",
            0xE06D_7363 => "C++ exception",
            _ => "exception",
        }
    }

    /// Writes a fault report, then lets whoever was there before (the game, VODKA, Windows) carry on.
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        // One report at a time; a fault while writing one isn't reported again.
        if WRITING.fetch_add(1, Ordering::SeqCst) == 0 {
            // SAFETY: Windows passes a valid EXCEPTION_POINTERS whose ExceptionRecord is valid during the call.
            let rec = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()) };
            if let (Some(rec), Some((r, started))) = (rec, super::REPORTS.get()) {
                let code = rec.ExceptionCode as u32;
                let (module, offset) = module_of(rec.ExceptionAddress as usize);
                let body = format!(
                    // Module-relative numbers without `0x`, so redaction (which hides addresses) keeps them.
                    "kind: fault\nfault: {} (code {code:08X}) in {module} at {module}+{offset:X}\nuptime: {} s\nthread: {}\n",
                    code_name(code),
                    started.elapsed().as_secs(),
                    std::thread::current().name().unwrap_or("a game thread")
                );
                let _ = r.write("client", VERSION.get().copied().unwrap_or("?"), "fault", &body);
            }
        }
        let previous = PREVIOUS.load(Ordering::SeqCst);
        if previous != 0 {
            // SAFETY: `previous` came from SetUnhandledExceptionFilter and has the filter's signature.
            let f: unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32 = unsafe { std::mem::transmute(previous) };
            // SAFETY: the same pointer Windows gave us, passed on during the same call.
            return unsafe { f(info) };
        }
        CONTINUE_SEARCH
    }
}
