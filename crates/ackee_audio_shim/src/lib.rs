//! A C shim over audio middleware (FMOD Studio and Audiokinetic Wwise), built as
//! `ackee_audio_shim.dll` and loaded at run time by `ackee_audio_middleware` (Phase 83d), the
//! way `ackee_steam` is loaded for Steam.
//!
//! The backends are C++ (`src/fmod_shim.cpp`, `src/wwise_shim.cpp`), compiled by `build.rs`
//! only where `FMOD_SDK` or `WWISE_SDK` names the SDK; each defines `ackee_fmod_*` or
//! `ackee_wwise_*` functions with the signatures below. This file exports the
//! `ackee_audio_shim_*` functions `include/ackee_audio_shim.h` documents and sends each call to
//! the backend the shim object was made for. Built without either SDK -- in CI, on any machine
//! that has not licensed one -- [`ackee_audio_shim_backends`] is 0 and
//! [`ackee_audio_shim_create`] fails with a reason, so the engine falls back to no middleware.
#![expect(
    unsafe_code,
    reason = "the middleware shim is loaded and called through FFI"
)]

use std::ffi::{c_char, c_void};

/// The interface's version (`ACKEE_AUDIO_SHIM_VERSION`).
pub const VERSION: u32 = 1;
/// FMOD Studio.
pub const FMOD: u32 = 1;
/// Audiokinetic Wwise.
pub const WWISE: u32 = 2;

/// What [`ackee_audio_shim_create`] hands out: which backend, and its own object.
struct Shim {
    backend: u32,
    #[cfg_attr(
        not(any(ackee_fmod_sdk, ackee_wwise_sdk)),
        expect(dead_code, reason = "only a backend reads it")
    )]
    inner: *mut c_void,
}

/// Writes `reason` into a caller's error buffer.
fn write_error(err: *mut c_char, err_len: usize, reason: &str) {
    if err.is_null() || err_len == 0 {
        return;
    }
    let bytes = reason.as_bytes();
    let length = bytes.len().min(err_len - 1);
    // SAFETY: the caller promises `err` points at `err_len` writable bytes; at most
    // `err_len - 1` bytes and the terminating NUL are written.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), err.cast::<u8>(), length);
        *err.add(length) = 0;
    }
}

/// Declares one backend's C++ entry points.
macro_rules! backend {
    ($cfg:ident, $create:ident, $destroy:ident, $load:ident, $post:ident, $stop:ident,
     $param:ident, $object:ident, $remove:ident, $listener:ident, $update:ident) => {
        #[cfg($cfg)]
        unsafe extern "C" {
            fn $create(banks: *const c_char, err: *mut c_char, err_len: usize) -> *mut c_void;
            fn $destroy(shim: *mut c_void);
            fn $load(shim: *mut c_void, path: *const c_char) -> i32;
            fn $post(shim: *mut c_void, event: *const c_char, object: u64) -> u32;
            fn $stop(shim: *mut c_void, playing: u32, fade: f32);
            fn $param(shim: *mut c_void, name: *const c_char, value: f32, object: u64);
            fn $object(
                shim: *mut c_void,
                object: u64,
                position: *const f32,
                forward: *const f32,
                up: *const f32,
            );
            fn $remove(shim: *mut c_void, object: u64);
            fn $listener(
                shim: *mut c_void,
                position: *const f32,
                forward: *const f32,
                up: *const f32,
            );
            fn $update(shim: *mut c_void);
        }
    };
}

backend!(
    ackee_fmod_sdk,
    ackee_fmod_create,
    ackee_fmod_destroy,
    ackee_fmod_load_bank,
    ackee_fmod_post_event,
    ackee_fmod_stop,
    ackee_fmod_set_parameter,
    ackee_fmod_set_object,
    ackee_fmod_remove_object,
    ackee_fmod_set_listener,
    ackee_fmod_update
);
backend!(
    ackee_wwise_sdk,
    ackee_wwise_create,
    ackee_wwise_destroy,
    ackee_wwise_load_bank,
    ackee_wwise_post_event,
    ackee_wwise_stop,
    ackee_wwise_set_parameter,
    ackee_wwise_set_object,
    ackee_wwise_remove_object,
    ackee_wwise_set_listener,
    ackee_wwise_update
);

/// Sends a call to the shim's backend: `$fmod` and `$wwise` are the two backends' functions,
/// `$none` what a call to a backend this build lacks gives back.
macro_rules! dispatch {
    ($shim:expr, $none:expr, $fmod:ident, $wwise:ident ($($arg:expr),*)) => {{
        let Some(shim) = shim_ref($shim) else { return $none };
        match shim.backend {
            #[cfg(ackee_fmod_sdk)]
            // SAFETY: `inner` came from this backend's create and is live until destroy.
            FMOD => unsafe { $fmod(shim.inner $(, $arg)*) },
            #[cfg(ackee_wwise_sdk)]
            // SAFETY: as above, for Wwise.
            WWISE => unsafe { $wwise(shim.inner $(, $arg)*) },
            _ => {
                let _ = ($($arg,)*);
                $none
            }
        }
    }};
}

/// [`dispatch!`] for a call that gives nothing back.
macro_rules! dispatch_unit {
    ($shim:expr, $fmod:ident, $wwise:ident ($($arg:expr),*)) => {{
        let Some(shim) = shim_ref($shim) else { return };
        match shim.backend {
            #[cfg(ackee_fmod_sdk)]
            // SAFETY: `inner` came from this backend's create and is live until destroy.
            FMOD => unsafe { $fmod(shim.inner $(, $arg)*) },
            #[cfg(ackee_wwise_sdk)]
            // SAFETY: as above, for Wwise.
            WWISE => unsafe { $wwise(shim.inner $(, $arg)*) },
            _ => {
                let _ = ($($arg,)*);
            }
        }
    }};
}

/// The shim object behind a pointer from [`ackee_audio_shim_create`].
fn shim_ref<'a>(shim: *mut c_void) -> Option<&'a Shim> {
    // SAFETY: a non-null pointer is one this library's create returned and destroy has not
    // freed, as the header requires.
    unsafe { shim.cast::<Shim>().as_ref() }
}

/// `ACKEE_AUDIO_SHIM_VERSION`.
#[unsafe(no_mangle)]
pub extern "C" fn ackee_audio_shim_version() -> u32 {
    VERSION
}

/// The backends this build has, as bits.
#[unsafe(no_mangle)]
pub extern "C" fn ackee_audio_shim_backends() -> u32 {
    let mut backends = 0;
    if cfg!(ackee_fmod_sdk) {
        backends |= FMOD;
    }
    if cfg!(ackee_wwise_sdk) {
        backends |= WWISE;
    }
    backends
}

/// A backend's own object, or null with the reason written.
fn create_backend(
    backend: u32,
    banks: *const c_char,
    err: *mut c_char,
    err_len: usize,
) -> *mut c_void {
    match backend {
        #[cfg(ackee_fmod_sdk)]
        // SAFETY: the arguments are passed through with the same contract.
        FMOD => unsafe { ackee_fmod_create(banks, err, err_len) },
        #[cfg(ackee_wwise_sdk)]
        // SAFETY: as above.
        WWISE => unsafe { ackee_wwise_create(banks, err, err_len) },
        _ => {
            let _ = banks;
            let name = match backend {
                FMOD => {
                    "FMOD (set FMOD_SDK to FMOD Studio's API directory and rebuild ackee_audio_shim)"
                }
                WWISE => {
                    "Wwise (set WWISE_SDK to Wwise's SDK directory and rebuild ackee_audio_shim)"
                }
                _ => "an unknown backend",
            };
            write_error(
                err,
                err_len,
                &format!("ackee_audio_shim was built without {name}"),
            );
            std::ptr::null_mut()
        }
    }
}

/// Starts a backend.
///
/// # Safety
///
/// `banks` is a NUL-terminated string or null; `err` points at `err_len` writable bytes or is
/// null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_create(
    backend: u32,
    banks: *const c_char,
    err: *mut c_char,
    err_len: usize,
) -> *mut c_void {
    let inner = create_backend(backend, banks, err, err_len);
    if inner.is_null() {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(Shim { backend, inner })).cast()
}

/// Shuts a backend down.
///
/// # Safety
///
/// `shim` is null or from [`ackee_audio_shim_create`], not destroyed before.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_destroy(shim: *mut c_void) {
    if shim.is_null() {
        return;
    }
    dispatch_unit!(shim, ackee_fmod_destroy, ackee_wwise_destroy());
    // SAFETY: made by Box::into_raw in create and destroyed once.
    drop(unsafe { Box::from_raw(shim.cast::<Shim>()) });
}

/// Loads a bank.
///
/// # Safety
///
/// `shim` is live; `path` is a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_load_bank(shim: *mut c_void, path: *const c_char) -> i32 {
    dispatch!(shim, -1, ackee_fmod_load_bank, ackee_wwise_load_bank(path))
}

/// Starts an event.
///
/// # Safety
///
/// `shim` is live; `event` is a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_post_event(
    shim: *mut c_void,
    event: *const c_char,
    object: u64,
) -> u32 {
    dispatch!(
        shim,
        0,
        ackee_fmod_post_event,
        ackee_wwise_post_event(event, object)
    )
}

/// Stops a playing event.
///
/// # Safety
///
/// `shim` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_stop(shim: *mut c_void, playing: u32, fade: f32) {
    dispatch_unit!(shim, ackee_fmod_stop, ackee_wwise_stop(playing, fade))
}

/// Sets a parameter.
///
/// # Safety
///
/// `shim` is live; `name` is a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_set_parameter(
    shim: *mut c_void,
    name: *const c_char,
    value: f32,
    object: u64,
) {
    dispatch_unit!(
        shim,
        ackee_fmod_set_parameter,
        ackee_wwise_set_parameter(name, value, object)
    )
}

/// Places a game object.
///
/// # Safety
///
/// `shim` is live; the vectors point at three floats each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_set_object(
    shim: *mut c_void,
    object: u64,
    position: *const f32,
    forward: *const f32,
    up: *const f32,
) {
    dispatch_unit!(
        shim,
        ackee_fmod_set_object,
        ackee_wwise_set_object(object, position, forward, up)
    )
}

/// Forgets a game object.
///
/// # Safety
///
/// `shim` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_remove_object(shim: *mut c_void, object: u64) {
    dispatch_unit!(
        shim,
        ackee_fmod_remove_object,
        ackee_wwise_remove_object(object)
    )
}

/// Places the listener.
///
/// # Safety
///
/// `shim` is live; the vectors point at three floats each.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_set_listener(
    shim: *mut c_void,
    position: *const f32,
    forward: *const f32,
    up: *const f32,
) {
    dispatch_unit!(
        shim,
        ackee_fmod_set_listener,
        ackee_wwise_set_listener(position, forward, up)
    )
}

/// Runs the backend's frame.
///
/// # Safety
///
/// `shim` is live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ackee_audio_shim_update(shim: *mut c_void) {
    dispatch_unit!(shim, ackee_fmod_update, ackee_wwise_update())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stub_has_no_backends_and_says_why() {
        assert_eq!(ackee_audio_shim_version(), VERSION);
        if ackee_audio_shim_backends() != 0 {
            return; // Built against an SDK: nothing to say about the stub.
        }
        let mut err = [0 as c_char; 256];
        // SAFETY: a null banks pointer and a 256-byte error buffer.
        let shim =
            unsafe { ackee_audio_shim_create(FMOD, std::ptr::null(), err.as_mut_ptr(), err.len()) };
        assert!(shim.is_null());
        // SAFETY: the shim wrote a NUL-terminated string into the buffer.
        let reason = unsafe { std::ffi::CStr::from_ptr(err.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        assert!(reason.contains("FMOD_SDK"), "{reason}");
        // Calls on a null shim do nothing.
        // SAFETY: null is allowed and ignored.
        unsafe {
            assert_eq!(ackee_audio_shim_post_event(shim, c"x".as_ptr(), 0), 0);
            ackee_audio_shim_update(shim);
            ackee_audio_shim_destroy(shim);
        }
    }
}
