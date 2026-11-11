//! What the game is doing, kept up to date as it runs so a report can say.
//!
//! Process-wide on purpose: a crash report describes the process. Setting a value is a lock
//! and a copy, done at the moments the value changes (a scene load, the renderer coming up),
//! apart from the frame, which is an atomic store. With the native crash monitor running
//! (Phase 29b), each change is also sent to it, since a process that faulted cannot be asked.

use std::path::PathBuf;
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
    pub build: Option<String>,
    pub abi_minor: Option<u32>,
    pub scene: Option<String>,
    pub modules: Vec<String>,
    pub gpu: Option<GpuInfo>,
    pub gpu_breadcrumbs: Option<crate::report::GpuBreadcrumbs>,
}

/// Everything a report says about the run, at one moment: what the panic hook reads in the
/// process, and what the native crash monitor is sent.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(crate) struct Snapshot {
    pub game: String,
    pub game_version: Option<String>,
    /// The build id `ackee package` stamped into the game (Phase 69d).
    #[serde(default)]
    pub build: Option<String>,
    pub abi_minor: Option<u32>,
    pub scene: Option<String>,
    pub modules: Vec<String>,
    pub gpu: Option<GpuInfo>,
    pub frame: u64,
    pub uptime_secs: f64,
    pub caught_panics: u64,
    pub recent_panics: Vec<String>,
    /// This run's log file, which the monitor reads the log's last lines from.
    pub log_file: Option<PathBuf>,
    /// What the GPU was doing when the device was lost (Phase 85e).
    #[serde(default)]
    pub gpu_breadcrumbs: Option<crate::report::GpuBreadcrumbs>,
}

static CONTEXT: Mutex<Context> = Mutex::new(Context {
    game: String::new(),
    game_version: None,
    build: None,
    abi_minor: None,
    scene: None,
    modules: Vec::new(),
    gpu: None,
    gpu_breadcrumbs: None,
});
static FRAME: AtomicU64 = AtomicU64::new(0);
static STARTED: OnceLock<Instant> = OnceLock::new();

/// How often the frame is sent to the native crash monitor, in frames.
const FRAME_EVERY: u64 = 60;

fn context() -> MutexGuard<'static, Context> {
    // A panic while the lock was held must not stop the report that panic is for.
    CONTEXT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Seconds since the run started (since the first call that touched the context).
pub(crate) fn uptime_secs() -> f64 {
    STARTED.get_or_init(Instant::now).elapsed().as_secs_f64()
}

pub(crate) fn mark_start() {
    STARTED.get_or_init(Instant::now);
}

/// The run as it is now.
pub(crate) fn snapshot() -> Snapshot {
    let (caught_panics, recent_panics) = crate::hook::panics();
    let context = context();
    Snapshot {
        game: context.game.clone(),
        game_version: context.game_version.clone(),
        build: context.build.clone(),
        abi_minor: context.abi_minor,
        scene: context.scene.clone(),
        modules: context.modules.clone(),
        gpu: context.gpu.clone(),
        frame: FRAME.load(Ordering::Relaxed),
        uptime_secs: uptime_secs(),
        caught_panics,
        recent_panics,
        log_file: crate::hook::log_file(),
        gpu_breadcrumbs: context.gpu_breadcrumbs.clone(),
    }
}

/// Applies a change and tells the native monitor, outside the lock.
fn change(update: impl FnOnce(&mut Context)) {
    update(&mut context());
    crate::native::context_changed();
}

/// The game's name and, where it has one, its version.
pub fn set_game(name: &str, version: Option<&str>) {
    mark_start();
    change(|context| {
        context.game = name.to_owned();
        context.game_version = version.map(str::to_owned);
    });
}

/// The build id `ackee package` stamped into the game (`game.toml`'s `build_id`, Phase 69d):
/// which upload to a store and which uploaded symbols a crash came from.
pub fn set_build(build: Option<&str>) {
    change(|context| context.build = build.map(str::to_owned));
}

/// The scripting ABI's minor version this build of the engine speaks.
pub fn set_abi_minor(minor: u32) {
    change(|context| context.abi_minor = Some(minor));
}

/// The scene being played, by path, or `None` between scenes.
pub fn set_scene(scene: Option<&str>) {
    change(|context| context.scene = scene.map(str::to_owned));
}

/// The gameplay modules loaded, as `name (language, toolchain)` or a file name.
pub fn set_modules(modules: Vec<String>) {
    change(|context| context.modules = modules);
}

/// The GPU the renderer came up on.
pub fn set_gpu(gpu: GpuInfo) {
    change(|context| context.gpu = Some(gpu));
}

/// What the GPU was doing when the device was lost: the renderer sets it just before it
/// writes the report (Phase 85e).
pub fn set_gpu_breadcrumbs(breadcrumbs: Option<crate::report::GpuBreadcrumbs>) {
    change(|context| context.gpu_breadcrumbs = breadcrumbs);
}

/// The frame the game is on. The native monitor hears it once a second or so.
pub fn set_frame(frame: u64) {
    FRAME.store(frame, Ordering::Relaxed);
    if frame.is_multiple_of(FRAME_EVERY) {
        crate::native::frame_changed(frame, uptime_secs());
    }
}

/// Clears everything a test set, so tests in one process do not see each other's values.
#[doc(hidden)]
pub fn reset_for_tests() {
    *context() = Context::default();
    FRAME.store(0, Ordering::Relaxed);
}
