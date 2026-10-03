//! What the game is doing, kept up to date as it runs so a report can say.
//!
//! Process-wide on purpose: a crash report describes the process. Setting a value is a lock
//! and a copy, done at the moments the value changes (a scene load, the renderer coming up),
//! apart from the frame, which is an atomic store.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Instant;

use serde::{Deserialize, Serialize};

/// The GPU the game renders on, as the renderer found it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub adapter: String,
    pub backend: String,
    pub device_type: String,
    /// The driver's name and version as the backend reports them.
    pub driver: String,
    pub driver_info: String,
    /// The renderer's capability tier (`full` or `downlevel`).
    pub tier: String,
}

#[derive(Debug, Default)]
pub(crate) struct Context {
    pub game: String,
    pub game_version: Option<String>,
    pub abi_minor: Option<u32>,
    pub scene: Option<String>,
    pub modules: Vec<String>,
    pub gpu: Option<GpuInfo>,
}

static CONTEXT: Mutex<Context> = Mutex::new(Context {
    game: String::new(),
    game_version: None,
    abi_minor: None,
    scene: None,
    modules: Vec::new(),
    gpu: None,
});
static FRAME: AtomicU64 = AtomicU64::new(0);
static STARTED: OnceLock<Instant> = OnceLock::new();

pub(crate) fn context() -> MutexGuard<'static, Context> {
    // A panic while the lock was held must not stop the report that panic is for.
    CONTEXT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn frame() -> u64 {
    FRAME.load(Ordering::Relaxed)
}

/// Seconds since the run started (since the first call that touched the context).
pub(crate) fn uptime_secs() -> f64 {
    STARTED.get_or_init(Instant::now).elapsed().as_secs_f64()
}

pub(crate) fn mark_start() {
    STARTED.get_or_init(Instant::now);
}

/// The game's name and, where it has one, its version.
pub fn set_game(name: &str, version: Option<&str>) {
    mark_start();
    let mut context = context();
    context.game = name.to_owned();
    context.game_version = version.map(str::to_owned);
}

/// The scripting ABI's minor version this build of the engine speaks.
pub fn set_abi_minor(minor: u32) {
    context().abi_minor = Some(minor);
}

/// The scene being played, by path, or `None` between scenes.
pub fn set_scene(scene: Option<&str>) {
    context().scene = scene.map(str::to_owned);
}

/// The gameplay modules loaded, as `name (language, toolchain)` or a file name.
pub fn set_modules(modules: Vec<String>) {
    context().modules = modules;
}

/// The GPU the renderer came up on.
pub fn set_gpu(gpu: GpuInfo) {
    context().gpu = Some(gpu);
}

/// The frame the game is on.
pub fn set_frame(frame: u64) {
    FRAME.store(frame, Ordering::Relaxed);
}

/// Clears everything a test set, so tests in one process do not see each other's values.
#[doc(hidden)]
pub fn reset_for_tests() {
    *context() = Context::default();
    FRAME.store(0, Ordering::Relaxed);
}
