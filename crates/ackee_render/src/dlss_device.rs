//! Whether a renderer may drive NVIDIA DLSS (Phase 22), and what it can.
//!
//! **DLSS is asked for, never assumed.** A renderer only goes near NVIDIA Streamline when the
//! process has asked for DLSS (or a low latency mode) before creating it: [`allow_dlss`] (the
//! windowed player does, for the game on screen) or `ACKEE_DLSS=on`. Everything else -- headless
//! runs, `ackee render`, parity, the editor, every test that does not ask -- creates its instance
//! and device exactly as a machine without NVIDIA's files does, loads nothing, and has
//! [`crate::RenderCaps::dlss`] off. So files that happen to sit beside a binary can neither change
//! what a renderer draws nor stall its creation.
//!
//! Streamline has to be there before the graphics device is, so where it is asked for the
//! instance comes from [`crate::streamline`]. Any failure falls back to the plain instance with a
//! line in the log, since a renderer must start either way.

use std::sync::atomic::{AtomicBool, Ordering};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets renderers created from now on drive NVIDIA DLSS where the machine can (`true`), or makes
/// them as if it could not (`false`, the default). Read when a renderer's instance and device are
/// created, so it is called before them; a renderer already made keeps what it was made with.
///
/// Off by default because DLSS needs the renderer made differently (through NVIDIA Streamline),
/// and a renderer that did not ask for DLSS -- a test, a screenshot, a parity run -- must be made
/// the same way whether or not NVIDIA's files sit beside the executable. The windowed player asks; `ACKEE_DLSS=on` asks for any process,
/// and `ACKEE_DLSS=off` refuses whatever was asked.
pub fn allow_dlss(allowed: bool) {
    ALLOWED.store(allowed, Ordering::Relaxed);
}

/// Whether a renderer created now may drive DLSS: asked for through [`allow_dlss`] or
/// `ACKEE_DLSS=on`, and not refused by `ACKEE_DLSS=off`.
pub(crate) fn dlss_asked_for() -> bool {
    if crate::RenderCaps::dlss_forced_off() {
        return false;
    }
    ALLOWED.load(Ordering::Relaxed)
        || ackee_core::cvar::switch("r.dlss") == ackee_core::cvar::Switch::On
}

/// A wgpu instance from `descriptor`, made through NVIDIA Streamline where that was asked for and
/// serves the adapter it would pick ([`crate::streamline`]), and plainly otherwise.
pub(crate) fn create_instance(descriptor: impl Fn() -> wgpu::InstanceDescriptor) -> wgpu::Instance {
    #[cfg(windows)]
    if let Some(instance) = crate::streamline::create_instance(&descriptor()) {
        return instance;
    }
    wgpu::Instance::new(descriptor())
}

/// Whether DLSS Super Resolution runs on `adapter`, as Streamline says where it runs; else why
/// it does not.
pub(crate) fn probe(adapter: &wgpu::Adapter) -> Result<(), ackee_upscale::UpscaleError> {
    ackee_upscale::dlss::probe_adapter(&adapter.get_info())?;
    #[cfg(windows)]
    return crate::streamline::probe(adapter, ackee_streamline::Feature::SuperResolution);
    #[cfg(not(windows))]
    Err(ackee_upscale::UpscaleError::Unavailable(
        "DLSS is for Windows only".to_owned(),
    ))
}

/// Whether Ray Reconstruction runs on `adapter`, as [`probe`] for DLSS.
pub(crate) fn probe_ray_reconstruction(
    adapter: &wgpu::Adapter,
) -> Result<(), ackee_upscale::UpscaleError> {
    ackee_upscale::dlss::probe_adapter(&adapter.get_info())?;
    #[cfg(windows)]
    return crate::streamline::probe(adapter, ackee_streamline::Feature::RayReconstruction);
    #[cfg(not(windows))]
    Err(ackee_upscale::UpscaleError::Unavailable(
        "DLSS is for Windows only".to_owned(),
    ))
}

/// Whether Streamline serves `device`, which is what DLSS needs of one. Only asked where DLSS was
/// asked for and the adapter could run it.
pub(crate) fn served(device: &wgpu::Device) -> Result<(), String> {
    #[cfg(windows)]
    if crate::streamline::serves(device) {
        return Ok(());
    }
    let _ = device;
    Err(
        "NVIDIA Streamline does not serve this device (one from outside the renderer, or a \
         second renderer beside the one it serves)"
            .to_owned(),
    )
}
