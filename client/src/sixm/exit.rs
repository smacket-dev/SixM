//! SixM: the clean leave (Bye) under VODKA.
//!
//! Upstream sends its ready-made Bye from `DllMain(DLL_PROCESS_DETACH)` (`core/parting.rs`). That only runs
//! when the process ends through `ExitProcess`. VODKA ends on purpose with `TerminateProcess(GetCurrentProcess())`
//! (`larp-hle/src/modules/lifecycle.rs` `end`, `larp-gpu/src/host.rs` `window_gone`: a normal exit crashed in
//! frame generation's teardown). No DLL code runs then, so the server only drops us after its 10 s timeout
//! (seen in the first VODKA test, 2026-12-13).
//!
//! This swaps the `TerminateProcess` entries in the exe's own import table (the way `core/pads.rs` swaps
//! XInput) for a wrapper. When the target is this process, the wrapper sends the parting Bye
//! (`parting::send`: one `sendto`, never waits) and then calls the real `TerminateProcess`. Every other call
//! passes straight through. The title's own `TerminateProcess` goes through VODKA's HLE export, which ends in
//! the same import, so that path is covered too.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{VirtualProtect, PAGE_READWRITE};
use windows_sys::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId, GetProcessId};

type Terminate = unsafe extern "system" fn(HANDLE, u32) -> i32;

static REAL: AtomicUsize = AtomicUsize::new(0);

/// True for a handle that names this process: the pseudo-handle, or a real handle with our id.
fn is_self(process: HANDLE) -> bool {
    // SAFETY: plain queries; GetProcessId returns 0 for a bad handle.
    unsafe { process == GetCurrentProcess() || GetProcessId(process) == GetCurrentProcessId() }
}

unsafe extern "system" fn terminate(process: HANDLE, code: u32) -> i32 {
    if is_self(process) {
        crate::core::parting::send();
    }
    let real = REAL.load(Relaxed);
    if real == 0 {
        return 0;
    }
    // SAFETY: the address the exe's import table held for TerminateProcess.
    unsafe { std::mem::transmute::<usize, Terminate>(real)(process, code) }
}

/// SixM v0.4: the console's `quit`: ends the game as VODKA does, at once.
pub fn quit() {
    // SAFETY: this process's own pseudo-handle.
    unsafe { windows_sys::Win32::System::Threading::TerminateProcess(GetCurrentProcess(), 0) };
}

/// Swaps the exe's `TerminateProcess` imports. Returns a line for the log.
pub fn install() -> Result<String, String> {
    // SAFETY: the process's own exe, mapped for as long as the process runs.
    let base = unsafe { GetModuleHandleW(std::ptr::null()) } as usize;
    let mut info: MODULEINFO = unsafe { std::mem::zeroed() };
    // SAFETY: our process and module, room for the info.
    if unsafe { GetModuleInformation(GetCurrentProcess(), base as _, &mut info, std::mem::size_of::<MODULEINFO>() as u32) } == 0 {
        return Err("can't read the exe's module size".into());
    }
    // SAFETY: the mapped image, SizeOfImage bytes from its base (headers and sections are readable).
    let image = unsafe { std::slice::from_raw_parts(base as *const u8, info.SizeOfImage as usize) };
    // Any DLL: kernel32.dll, or an api-ms-win-core-processthreads set, depending on how it was linked.
    let found = crate::core::pads::find_imports(image, "", &["TerminateProcess"]);
    if found.is_empty() {
        return Err("the exe imports no TerminateProcess".into());
    }
    for (_, rva) in &found {
        let slot = (base + rva) as *mut usize;
        let mut old = 0u32;
        // SAFETY: one pointer-sized, aligned slot of the exe's import table; protection restored after.
        unsafe {
            if VirtualProtect(slot as *const c_void, 8, PAGE_READWRITE, &mut old) == 0 {
                return Err("can't unprotect the TerminateProcess import".into());
            }
            let real = slot.read();
            if real != terminate as Terminate as usize {
                // All slots point at the same kernel function; keep the first real one.
                let _ = REAL.compare_exchange(0, real, Relaxed, Relaxed);
                slot.write(terminate as Terminate as usize);
            }
            VirtualProtect(slot as *const c_void, 8, old, &mut old);
        }
    }
    Ok(format!("sixm: clean leave on TerminateProcess ({} import slot(s) wrapped)", found.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_its_own_process() {
        // SAFETY: plain queries.
        assert!(is_self(unsafe { GetCurrentProcess() }));
        assert!(!is_self(std::ptr::null_mut()));
    }
}
