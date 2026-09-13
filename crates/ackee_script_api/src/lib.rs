//! The stable C ABI exposed to gameplay modules written in C++ or Rust.
//!
//! Everything that crosses the module boundary is `#[repr(C)]` and uses
//! `extern "C"` functions. The API is versioned: a module declares the major
//! version it was built against and the host refuses incompatible modules.
//! The C header (`sdk/cpp/include/ackee/ackee_api.h`) will be generated from
//! this crate with cbindgen in Phase 2.

/// Major ABI version. Bumped only for breaking changes.
pub const ACKEE_API_VERSION_MAJOR: u32 = 1;
/// Minor ABI version. Bumped when functions are appended to the API table.
pub const ACKEE_API_VERSION_MINOR: u32 = 0;

/// Returns the ABI version as `major << 16 | minor`.
#[unsafe(no_mangle)]
pub extern "C" fn ackee_api_version() -> u32 {
    (ACKEE_API_VERSION_MAJOR << 16) | ACKEE_API_VERSION_MINOR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_version_round_trips() {
        let v = ackee_api_version();
        assert_eq!(v >> 16, ACKEE_API_VERSION_MAJOR);
        assert_eq!(v & 0xFFFF, ACKEE_API_VERSION_MINOR);
    }
}
