//! Core types for Ackee Engine: math, logging, time, generational handles and errors.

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
