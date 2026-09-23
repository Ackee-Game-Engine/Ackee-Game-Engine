//! A C shim over NVIDIA NGX, loaded at run time by `ackee_upscale::dlss` (Phase 22). Not
//! written yet: built without the DLSS SDK it reports that it has no NGX in it.

/// The shim's interface version, or 0 when it was built without the DLSS SDK.
#[unsafe(no_mangle)]
pub extern "C" fn ackee_ngx_version() -> u32 {
    0
}
