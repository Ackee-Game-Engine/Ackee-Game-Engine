//! Crash reports (Phase 29, ADR 0074).
//!
//! A game that crashes should leave behind what happened, where it ran and what it was doing.
//! This crate keeps the second and third as the game runs ([`set_game`], [`set_scene`],
//! [`set_frame`], [`set_gpu`] and the rest; [`SystemInfo`]: the machine), and on a crash writes
//! all three into `<crash dir>/<time>/report.json` ([`Report`]).
//!
//! **Panics.** [`install`] sets a panic hook that only *records* each panic — its message,
//! where it was raised, the thread and a backtrace — because the hook runs before any
//! `catch_unwind` can catch it, and the engine catches panics on purpose: at the C ABI
//! boundary, in the VFS workers, in Rust modules' own SDK. A recorded panic that is caught is
//! counted in the next report and nothing more. A panic that ends the run reaches
//! [`run_guarded`] around the player's whole run (panics on worker and render threads are
//! carried there by the pool and the render thread), which writes the report from the last
//! record and returns.
//!
//! **Native crashes.** `start_monitor` starts a second process that writes a minidump and a
//! report when the game faults: an access violation, a stack overflow, an illegal instruction.
//!
//! **Sending.** With a DSN (`configure_sending`) and the player's consent
//! (`set_crash_consent`), the reports earlier runs left are sent on a background thread
//! through the Sentry protocol (see the `send` module).
//!
//! **Symbols.** `ackee package --upload-symbols` sends a build's PDBs to the project's Sentry
//! or GlitchTip, so native crashes symbolicate (see the `symbols` module, Phase 69d); the
//! build id it stamps into `game.toml` goes into every report ([`set_build`]).
//!
//! **Telemetry.** Opt-in and separate: how the game runs on players' machines, queued beside
//! the logs and sent on the next start (see the `telemetry` module).

mod compose;
mod context;
mod crash_test;
mod hook;
mod native;
mod report;
#[cfg(not(target_arch = "wasm32"))]
mod send;
#[cfg(not(target_arch = "wasm32"))]
pub mod symbols;
mod system;
#[cfg(not(target_arch = "wasm32"))]
mod telemetry;

pub use context::{
    GpuInfo, reset_for_tests, set_abi_minor, set_build, set_frame, set_game, set_gpu,
    set_gpu_breadcrumbs, set_modules, set_scene,
};
pub use crash_test::crash_for_test;
pub use hook::{Crash, Settings, install, installed, run_guarded, write_report};
pub use native::MONITOR_FLAG;
#[cfg(not(target_arch = "wasm32"))]
pub use native::{run_monitor, start_monitor};
pub use report::{
    CommandListBreadcrumbs, EngineInfo, GameInfo, GpuBreadcrumbs, PanicInfo, REPORT_FILE, Report,
    ReportKind, RunInfo, SCHEMA,
};
#[cfg(not(target_arch = "wasm32"))]
pub use send::{
    CRASH_CONSENT_SETTING, Consent, Dsn, Sent, configure_sending, crash_consent, pending_reports,
    send_pending, sending_configured, set_crash_consent,
};
pub use system::SystemInfo;
#[cfg(not(target_arch = "wasm32"))]
pub use telemetry::{
    TELEMETRY_CONSENT_SETTING, TELEMETRY_SCHEMA, enable_telemetry, end_telemetry_session,
    send_queued, set_telemetry_consent, telemetry_configured, telemetry_consent, telemetry_frame,
    telemetry_scene_loaded,
};

/// The engine's version, as its crates are numbered.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The commit the engine was built from (`unknown` outside a repository; `ACKEE_BUILD_COMMIT`
/// overrides it).
pub const ENGINE_COMMIT: &str = env!("ACKEE_BUILD_COMMIT");

/// The name of a native crash's minidump, beside its report.
pub const MINIDUMP_FILE: &str = "minidump.dmp";
