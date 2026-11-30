//! Core types for Ackee Engine: math, logging, profiling and traces, console variables and the
//! console, spatial splits, tasks, time and generational handles.

pub mod console;
pub mod cvar;
pub mod ease;
pub mod handle;
pub mod log;
pub mod mathf;
pub mod memory;
pub mod profile;
pub mod spatial;
pub mod strings;
pub mod tasks;
pub mod time;
pub mod trace;

/// Math types (vectors, quaternions, matrices). Re-exported from `glam`.
pub mod math {
    pub use glam::*;
}

pub use handle::{Handle, Pool};
pub use time::{
    ClockReading, FixedTime, FixedTimestep, MAX_TIME_SCALE, Time, WallClock, civil_from_unix,
};

/// Engine version, taken from the workspace `Cargo.toml`.
pub const ENGINE_VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_version_is_semver() {
        assert_eq!(ENGINE_VERSION.split('.').count(), 3);
    }
}
