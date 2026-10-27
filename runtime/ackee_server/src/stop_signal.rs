//! Stopping cleanly when asked (Phase 88b): `SIGTERM` and `SIGINT` on Linux (what `docker
//! stop`, systemd and Kubernetes send), Ctrl+C, Ctrl+Break, closing the console and a system
//! shutdown on Windows. The handler only sets a flag; the loop sees it between ticks, drains
//! and stops as it would after `--frames`, so the report, saves and logs are written.
#![expect(
    unsafe_code,
    reason = "signal handlers are installed through the operating system's C interface"
)]

use std::sync::atomic::{AtomicBool, Ordering};

static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether the server has been asked to stop.
pub fn asked() -> bool {
    ASKED.load(Ordering::Relaxed)
}

#[cfg(unix)]
pub fn install() {
    extern "C" fn on_signal(_: libc::c_int) {
        ASKED.store(true, Ordering::Relaxed);
    }
    let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe {
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
    }
}

#[cfg(windows)]
pub fn install() {
    use windows::Win32::System::Console::SetConsoleCtrlHandler;
    use windows::core::BOOL;
    unsafe extern "system" fn on_event(_kind: u32) -> BOOL {
        ASKED.store(true, Ordering::Relaxed);
        // Handled: Windows gives a console close or shutdown a few seconds more, which the loop
        // uses to stop.
        BOOL(1)
    }
    // SAFETY: the handler only stores to an atomic.
    if let Err(error) = unsafe { SetConsoleCtrlHandler(Some(on_event), true) } {
        ackee_engine::core::log::warn!(%error, "Ctrl+C will not stop the server cleanly");
    }
}

#[cfg(not(any(unix, windows)))]
pub fn install() {}
