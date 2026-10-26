//! Audio middleware (Phase 83d): FMOD Studio or Audiokinetic Wwise, loaded at run time through
//! `ackee_audio_shim.dll`, with a null fallback.
//!
//! A project that licenses FMOD or Wwise names it in `ackee.toml`'s `[audio.middleware]`;
//! gameplay posts its events and sets its parameters through the [`Middleware`] trait, and the
//! engine places the listener and the objects events play on once a frame. Neither SDK is in
//! the repository or installed by it: the shim is built against whichever SDK `FMOD_SDK` or
//! `WWISE_SDK` names (see `crates/ackee_audio_shim`), and the engine loads it from beside the
//! executable. Where there is no shim, or it was built without the backend asked for, [`load`]
//! gives back a [`NullMiddleware`] that says why and does nothing.
//!
//! **Out of the replay.** What middleware plays is decided inside it, on its own thread and
//! clock; nothing it does is in the game report, and the null backend changes nothing a report
//! prints, so a project with middleware replays and compares between languages as one without.
//! The engine keeps a log of what gameplay asked for ([`Middleware::calls`]) for the debugger,
//! never for the report.
#![expect(
    unsafe_code,
    reason = "the middleware shim is a DLL loaded and called through FFI"
)]

use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};

/// Which middleware a project uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MiddlewareKind {
    Fmod,
    Wwise,
}

impl MiddlewareKind {
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "fmod" => Some(Self::Fmod),
            "wwise" => Some(Self::Wwise),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fmod => "fmod",
            Self::Wwise => "wwise",
        }
    }

    /// The shim's number for it (`ACKEE_AUDIO_SHIM_*`).
    fn bit(self) -> u32 {
        match self {
            Self::Fmod => 1,
            Self::Wwise => 2,
        }
    }
}

/// The shim's file name.
pub const LIBRARY: &str = if cfg!(windows) {
    "ackee_audio_shim.dll"
} else if cfg!(target_os = "macos") {
    "libackee_audio_shim.dylib"
} else {
    "libackee_audio_shim.so"
};

/// The shim interface this engine speaks.
pub const INTERFACE: u32 = 1;

/// What gameplay asked middleware for, as the debugger lists it.
#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    LoadBank(String),
    Post {
        event: String,
        object: u64,
    },
    Stop {
        playing: u32,
        fade: f32,
    },
    Parameter {
        name: String,
        value: f32,
        object: u64,
    },
}

/// Middleware, real or null.
pub trait Middleware: Send + Sync + std::fmt::Debug {
    /// `fmod`, `wwise` or `none`.
    fn name(&self) -> &str;
    /// Why there is no middleware, for the null backend.
    fn unavailable(&self) -> Option<&str> {
        None
    }
    fn load_bank(&mut self, path: &str) -> Result<(), String>;
    /// Starts an event on an object (0 for none); a playing id, 0 when nothing started.
    fn post_event(&mut self, event: &str, object: u64) -> u32;
    fn stop(&mut self, playing: u32, fade: f32);
    fn set_parameter(&mut self, name: &str, value: f32, object: u64);
    fn set_object(&mut self, object: u64, position: [f32; 3], forward: [f32; 3], up: [f32; 3]);
    fn remove_object(&mut self, object: u64);
    fn set_listener(&mut self, position: [f32; 3], forward: [f32; 3], up: [f32; 3]);
    /// Once a frame.
    fn update(&mut self);
    /// The last calls gameplay made, newest last (at most [`CALLS_KEPT`]).
    fn calls(&self) -> &[Call];
}

/// Calls kept for the debugger.
pub const CALLS_KEPT: usize = 64;

fn keep(calls: &mut Vec<Call>, call: Call) {
    if calls.len() == CALLS_KEPT {
        calls.remove(0);
    }
    calls.push(call);
}

/// No middleware: every call is noted and nothing plays.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NullMiddleware {
    pub reason: String,
    calls: Vec<Call>,
    next: u32,
}

impl NullMiddleware {
    pub fn new(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            calls: Vec::new(),
            next: 0,
        }
    }
}

impl Middleware for NullMiddleware {
    fn name(&self) -> &str {
        "none"
    }

    fn unavailable(&self) -> Option<&str> {
        Some(&self.reason)
    }

    fn load_bank(&mut self, path: &str) -> Result<(), String> {
        keep(&mut self.calls, Call::LoadBank(path.to_owned()));
        Ok(())
    }

    fn post_event(&mut self, event: &str, object: u64) -> u32 {
        keep(
            &mut self.calls,
            Call::Post {
                event: event.to_owned(),
                object,
            },
        );
        // Ids so a caller can stop what it started, as with a real backend.
        self.next = self.next.wrapping_add(1).max(1);
        self.next
    }

    fn stop(&mut self, playing: u32, fade: f32) {
        keep(&mut self.calls, Call::Stop { playing, fade });
    }

    fn set_parameter(&mut self, name: &str, value: f32, object: u64) {
        keep(
            &mut self.calls,
            Call::Parameter {
                name: name.to_owned(),
                value,
                object,
            },
        );
    }

    fn set_object(&mut self, _: u64, _: [f32; 3], _: [f32; 3], _: [f32; 3]) {}

    fn remove_object(&mut self, _: u64) {}

    fn set_listener(&mut self, _: [f32; 3], _: [f32; 3], _: [f32; 3]) {}

    fn update(&mut self) {}

    fn calls(&self) -> &[Call] {
        &self.calls
    }
}

type Version = unsafe extern "C" fn() -> u32;
type Create = unsafe extern "C" fn(u32, *const c_char, *mut c_char, usize) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type LoadBank = unsafe extern "C" fn(*mut c_void, *const c_char) -> i32;
type Post = unsafe extern "C" fn(*mut c_void, *const c_char, u64) -> u32;
type Stop = unsafe extern "C" fn(*mut c_void, u32, f32);
type Parameter = unsafe extern "C" fn(*mut c_void, *const c_char, f32, u64);
type Object = unsafe extern "C" fn(*mut c_void, u64, *const f32, *const f32, *const f32);
type Remove = unsafe extern "C" fn(*mut c_void, u64);
type Listener = unsafe extern "C" fn(*mut c_void, *const f32, *const f32, *const f32);
type Update = unsafe extern "C" fn(*mut c_void);

/// A backend in the loaded shim.
#[derive(Debug)]
pub struct ShimMiddleware {
    kind: MiddlewareKind,
    // Kept loaded for as long as its functions are used.
    _library: libloading::Library,
    shim: *mut c_void,
    destroy: Destroy,
    load_bank: LoadBank,
    post: Post,
    stop: Stop,
    parameter: Parameter,
    object: Object,
    remove: Remove,
    listener: Listener,
    update: Update,
    calls: Vec<Call>,
}

// SAFETY: the shim's object is used from one thread at a time (the engine's resource is behind
// `&mut`); the header asks only that calls are not made at once.
unsafe impl Send for ShimMiddleware {}

// SAFETY: every call into the shim takes `&mut self`; through `&self` only the Rust-side fields
// (the backend's kind, the calls noted) are read, so sharing a reference shares nothing of the
// shim's.
unsafe impl Sync for ShimMiddleware {}

impl Drop for ShimMiddleware {
    fn drop(&mut self) {
        // SAFETY: `shim` came from the library's create and is destroyed once, here.
        unsafe { (self.destroy)(self.shim) };
    }
}

fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

impl Middleware for ShimMiddleware {
    fn name(&self) -> &str {
        self.kind.name()
    }

    fn load_bank(&mut self, path: &str) -> Result<(), String> {
        keep(&mut self.calls, Call::LoadBank(path.to_owned()));
        let path_c = c_string(path);
        // SAFETY: a live shim and a NUL-terminated string.
        match unsafe { (self.load_bank)(self.shim, path_c.as_ptr()) } {
            0 => Ok(()),
            _ => Err(format!(
                "{} could not load the bank `{path}`",
                self.kind.name()
            )),
        }
    }

    fn post_event(&mut self, event: &str, object: u64) -> u32 {
        keep(
            &mut self.calls,
            Call::Post {
                event: event.to_owned(),
                object,
            },
        );
        let event = c_string(event);
        // SAFETY: a live shim and a NUL-terminated string.
        unsafe { (self.post)(self.shim, event.as_ptr(), object) }
    }

    fn stop(&mut self, playing: u32, fade: f32) {
        keep(&mut self.calls, Call::Stop { playing, fade });
        // SAFETY: a live shim.
        unsafe { (self.stop)(self.shim, playing, fade) }
    }

    fn set_parameter(&mut self, name: &str, value: f32, object: u64) {
        keep(
            &mut self.calls,
            Call::Parameter {
                name: name.to_owned(),
                value,
                object,
            },
        );
        let name = c_string(name);
        // SAFETY: a live shim and a NUL-terminated string.
        unsafe { (self.parameter)(self.shim, name.as_ptr(), value, object) }
    }

    fn set_object(&mut self, object: u64, position: [f32; 3], forward: [f32; 3], up: [f32; 3]) {
        // SAFETY: a live shim and three arrays of three floats.
        unsafe {
            (self.object)(
                self.shim,
                object,
                position.as_ptr(),
                forward.as_ptr(),
                up.as_ptr(),
            )
        }
    }

    fn remove_object(&mut self, object: u64) {
        // SAFETY: a live shim.
        unsafe { (self.remove)(self.shim, object) }
    }

    fn set_listener(&mut self, position: [f32; 3], forward: [f32; 3], up: [f32; 3]) {
        // SAFETY: a live shim and three arrays of three floats.
        unsafe { (self.listener)(self.shim, position.as_ptr(), forward.as_ptr(), up.as_ptr()) }
    }

    fn update(&mut self) {
        // SAFETY: a live shim.
        unsafe { (self.update)(self.shim) }
    }

    fn calls(&self) -> &[Call] {
        &self.calls
    }
}

/// Where the shim is looked for: `ACKEE_AUDIO_SHIM_DIR` if set, then the executable's
/// directory.
pub fn search_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if let Some(dir) = std::env::var_os("ACKEE_AUDIO_SHIM_DIR").filter(|d| !d.is_empty()) {
        directories.push(PathBuf::from(dir));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        directories.push(dir);
    }
    directories
}

/// Starts `kind` from the shim in the first of `directories` that has one, its banks under
/// `banks`; a [`NullMiddleware`] saying why when it cannot.
pub fn load(kind: MiddlewareKind, directories: &[PathBuf], banks: &Path) -> Box<dyn Middleware> {
    match open(kind, directories, banks) {
        Ok(middleware) => Box::new(middleware),
        Err(reason) => {
            ackee_core::log::warn!(%reason, middleware = kind.name(), "no audio middleware");
            Box::new(NullMiddleware::new(reason))
        }
    }
}

fn open(
    kind: MiddlewareKind,
    directories: &[PathBuf],
    banks: &Path,
) -> Result<ShimMiddleware, String> {
    let Some(path) = directories
        .iter()
        .map(|dir| dir.join(LIBRARY))
        .find(|path| path.is_file())
    else {
        return Err(format!(
            "no {LIBRARY} beside the game (build ackee_audio_shim with {} set)",
            match kind {
                MiddlewareKind::Fmod => "FMOD_SDK",
                MiddlewareKind::Wwise => "WWISE_SDK",
            }
        ));
    };
    let fail = |why: String| format!("{}: {why}", path.display());
    // SAFETY: loading runs the DLL's initialisers: our shim's, and the middleware's, which set
    // up their own state and do nothing else at load.
    let library = unsafe { libloading::Library::new(&path) }
        .map_err(|error| fail(format!("could not be loaded: {error}")))?;
    macro_rules! symbol {
        ($name:literal) => {{
            // SAFETY: the symbol's type is the one include/ackee_audio_shim.h declares.
            let symbol = unsafe { library.get($name) }.map_err(|error| {
                fail(format!(
                    "has no {}: {error}",
                    String::from_utf8_lossy(&$name[..$name.len() - 1])
                ))
            })?;
            *symbol
        }};
    }
    let version: Version = symbol!(b"ackee_audio_shim_version\0");
    let backends: Version = symbol!(b"ackee_audio_shim_backends\0");
    // SAFETY: both take nothing and return constants.
    let (version, backends) = unsafe { (version(), backends()) };
    if version != INTERFACE {
        return Err(fail(format!(
            "speaks interface {version}; this engine needs {INTERFACE}"
        )));
    }
    if backends & kind.bit() == 0 {
        return Err(fail(format!(
            "was built without {} (rebuild it with {} set)",
            kind.name(),
            match kind {
                MiddlewareKind::Fmod => "FMOD_SDK",
                MiddlewareKind::Wwise => "WWISE_SDK",
            }
        )));
    }
    let create: Create = symbol!(b"ackee_audio_shim_create\0");
    let mut middleware = ShimMiddleware {
        kind,
        shim: std::ptr::null_mut(),
        destroy: symbol!(b"ackee_audio_shim_destroy\0"),
        load_bank: symbol!(b"ackee_audio_shim_load_bank\0"),
        post: symbol!(b"ackee_audio_shim_post_event\0"),
        stop: symbol!(b"ackee_audio_shim_stop\0"),
        parameter: symbol!(b"ackee_audio_shim_set_parameter\0"),
        object: symbol!(b"ackee_audio_shim_set_object\0"),
        remove: symbol!(b"ackee_audio_shim_remove_object\0"),
        listener: symbol!(b"ackee_audio_shim_set_listener\0"),
        update: symbol!(b"ackee_audio_shim_update\0"),
        calls: Vec::new(),
        _library: library,
    };
    let banks = c_string(&banks.to_string_lossy());
    let mut error = [0 as c_char; 512];
    // SAFETY: a NUL-terminated string and a 512-byte buffer.
    let shim = unsafe { create(kind.bit(), banks.as_ptr(), error.as_mut_ptr(), error.len()) };
    if shim.is_null() {
        // SAFETY: the shim wrote a NUL-terminated message (or nothing: the buffer starts 0).
        let message = unsafe { std::ffi::CStr::from_ptr(error.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        // Nothing to destroy: forget the object so drop does not call destroy on null.
        middleware.destroy = noop_destroy;
        return Err(fail(if message.is_empty() {
            format!("{} did not start", kind.name())
        } else {
            message
        }));
    }
    middleware.shim = shim;
    Ok(middleware)
}

unsafe extern "C" fn noop_destroy(_: *mut c_void) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_shim_it_falls_back_to_null_and_says_why() {
        let dir = std::env::temp_dir().join("ackee-no-audio-shim-here");
        let middleware = load(MiddlewareKind::Wwise, &[dir], Path::new("banks"));
        assert_eq!(middleware.name(), "none");
        let reason = middleware.unavailable().unwrap();
        assert!(
            reason.contains(LIBRARY) && reason.contains("WWISE_SDK"),
            "{reason}"
        );
    }

    #[test]
    fn the_null_backend_notes_calls_and_hands_out_ids() {
        let mut null = NullMiddleware::new("none configured");
        null.load_bank("Master.bank").unwrap();
        let a = null.post_event("Play_Footstep", 7);
        let b = null.post_event("Play_Footstep", 7);
        assert!(a != 0 && b != a);
        null.set_parameter("Speed", 3.0, 0);
        null.stop(a, 0.5);
        assert_eq!(null.calls().len(), 5);
        assert_eq!(
            null.calls()[1],
            Call::Post {
                event: "Play_Footstep".into(),
                object: 7
            }
        );
        for i in 0..100 {
            null.set_parameter("x", i as f32, 0);
        }
        assert_eq!(null.calls().len(), CALLS_KEPT);
    }

    #[test]
    fn kinds_parse() {
        assert_eq!(MiddlewareKind::parse("FMOD"), Some(MiddlewareKind::Fmod));
        assert_eq!(MiddlewareKind::parse("wwise"), Some(MiddlewareKind::Wwise));
        assert_eq!(MiddlewareKind::parse("miles"), None);
    }
}
