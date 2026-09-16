//! Keeping the module library loaded for the life of the process.
//!
//! Hot reload unloads a module's old library. A running OrchestrateLang program uses Tokio,
//! whose process-wide state (the child-process signal handler for landlines, blocking-pool
//! threads) can outlive the program and point into that library. Pinning keeps each loaded
//! copy's code mapped, so reloading never pulls it out from under them. Each reload leaves
//! one old copy in memory; packaged games don't hot reload.

use std::sync::Once;

/// Pins the library (or executable) this code was loaded from, once per loaded copy.
pub(crate) fn pin_this_library() {
    static PINNED: Once = Once::new();
    PINNED.call_once(|| {
        if let Err(error) = platform::pin() {
            ackee::log(
                ackee::LogLevel::Warn,
                &format!(
                    "could not keep the OrchestrateLang module loaded ({error}); hot reloading it may crash"
                ),
            );
        }
    });
}

#[cfg(unix)]
mod platform {
    pub(super) fn pin() -> Result<(), String> {
        let address = super::pin_this_library as *const libc::c_void;
        // SAFETY: a zeroed `Dl_info` is a valid output buffer.
        let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
        // SAFETY: `address` is code in this image and `info` is writable.
        if unsafe { libc::dladdr(address, &mut info) } == 0 || info.dli_fname.is_null() {
            return Err("dladdr found no library".into());
        }
        // SAFETY: `dli_fname` names the image `address` is in, which is loaded; opening it
        // again with RTLD_NODELETE only adds a reference that is never released.
        let handle = unsafe { libc::dlopen(info.dli_fname, libc::RTLD_NOW | libc::RTLD_NODELETE) };
        if handle.is_null() {
            return Err("dlopen failed".into());
        }
        Ok(())
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW,
    };

    pub(super) fn pin() -> Result<(), String> {
        let address = super::pin_this_library as *const u16;
        let mut module = std::ptr::null_mut();
        // SAFETY: with FROM_ADDRESS the name argument is an address inside this module, and
        // `module` is writable. PIN keeps the module loaded until the process ends.
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                address,
                &mut module,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(())
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    pub(super) fn pin() -> Result<(), String> {
        Err("pinning isn't supported on this platform".into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pinning_succeeds_and_is_idempotent() {
        super::platform::pin().unwrap();
        super::pin_this_library();
        super::pin_this_library();
    }
}
