//! Logging. Engine code uses the re-exported `tracing` macros.

pub use tracing::{debug, error, info, trace, warn};

/// Installs the default console logger. Safe to call more than once; later
/// calls (or an already-installed subscriber) are ignored.
pub fn init() {
    let _ = tracing_subscriber::fmt().with_target(true).try_init();
}
