//! Making the wgpu instance and device DLSS can run on (Phase 22).
//!
//! NGX drives DLSS on wgpu's own device, and on Vulkan it needs instance and device extensions
//! wgpu does not enable by itself, which can only be enabled when the instance and the device
//! are created.
//!
//! **DLSS is asked for, never assumed.** A renderer only goes near the `ackee_ngx` shim when
//! the process has asked for DLSS before creating it: [`allow_dlss`] (the windowed player does,
//! for the game on screen) or `ACKEE_DLSS=on`. Everything else -- headless runs, `ackee
//! render`, parity, the editor, every test that does not ask -- creates its instance and device
//! exactly as a machine without the shim does, loads nothing, and has
//! [`crate::RenderCaps::dlss`] off. So a shim that happens to sit beside a binary can neither
//! change what a renderer draws nor stall its creation. (It did: when every renderer beside the
//! shim took this path, ten tests making renderers at once hung for good in most runs. The
//! trigger was a throwaway instance the first version made to look at the adapter before making
//! the one for DLSS; without it the same runs pass, but a renderer that did not ask is kept off
//! the path altogether.)
//!
//! Where DLSS is asked for:
//!
//! - **The instance** comes from `ackee_upscale::dlss`'s helpers when the backends include
//!   Vulkan, `ackee_ngx.dll` loads and speaks interface 1 or later, and the adapter that
//!   instance offers is an NVIDIA GPU that runs the Full tier.
//! - **The device** comes from the helpers when its adapter is such a GPU and its instance was
//!   created with NGX's extensions.
//! - Everything that calls into the shim or creates a Vulkan instance or device for NGX takes
//!   one process-wide lock, so two renderers created at once never enter NGX together.
//!
//! D3D12 needs neither the instance nor the device: NGX takes wgpu's D3D12 device as it is, so
//! there asking for DLSS only lets the capability be probed. Any failure falls back to the
//! plain instance or device with a line in the log, since a renderer must start either way.

use std::sync::atomic::{AtomicBool, Ordering};

static ALLOWED: AtomicBool = AtomicBool::new(false);

/// Lets renderers created from now on drive NVIDIA DLSS where the machine can (`true`), or makes
/// them as if it could not (`false`, the default). Read when a renderer's instance and device are
/// created, so it is called before them; a renderer already made keeps what it was made with.
///
/// Off by default because DLSS needs the renderer made differently on Vulkan (NGX's extensions,
/// through `ackee_upscale::dlss`), and a renderer that did not ask for DLSS -- a test, a
/// screenshot, a parity run -- must be made the same way whether or not the `ackee_ngx` shim
/// sits beside the executable. The windowed player asks; `ACKEE_DLSS=on` asks for any process,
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

/// A wgpu instance from `descriptor`, created with NGX's Vulkan extensions where DLSS was asked
/// for and can run on the adapter it would pick (see the module documentation), and plainly
/// otherwise.
pub(crate) fn create_instance(descriptor: impl Fn() -> wgpu::InstanceDescriptor) -> wgpu::Instance {
    #[cfg(windows)]
    if let Some(instance) = crate::streamline::create_instance(&descriptor()) {
        return instance;
    }
    #[cfg(windows)]
    if dlss_asked_for() {
        return windows::create_instance(descriptor);
    }
    wgpu::Instance::new(descriptor())
}

/// A device on `adapter` with NGX's Vulkan extensions, where DLSS was asked for, can run on it,
/// and its instance has NGX's instance extensions; `None` asks for the plain device.
pub(crate) fn request_device(
    adapter: &wgpu::Adapter,
    descriptor: &wgpu::DeviceDescriptor<'_>,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    #[cfg(windows)]
    if dlss_asked_for() && !crate::streamline::awaits_device() {
        return windows::request_device(adapter, descriptor);
    }
    let _ = (adapter, descriptor);
    None
}

/// NGX's Vulkan device extensions where DLSS was asked for and [`request_device`] would make a
/// DLSS device on `adapter`; empty everywhere else. For a device another path makes that must
/// carry them too: RTX Mega Geometry's ([`crate::mega_geometry`]).
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "read only by the Windows Vulkan device path")
)]
pub(crate) fn ngx_device_extensions(adapter: &wgpu::Adapter) -> Vec<std::ffi::CString> {
    // Streamline adds what its features need to the device itself.
    #[cfg(windows)]
    if dlss_asked_for() && !crate::streamline::awaits_device() {
        return windows::ngx_device_extensions(adapter);
    }
    let _ = adapter;
    Vec::new()
}

/// Whether DLSS could run on `adapter`: what Streamline says of it where Streamline runs, and
/// else what [`ackee_upscale::dlss::probe`] does.
pub(crate) fn probe(adapter: &wgpu::Adapter) -> Result<(), ackee_upscale::UpscaleError> {
    #[cfg(windows)]
    if crate::streamline::answers() {
        use ackee_upscale::dlss::streamline;
        return streamline::supported(adapter, ackee_streamline::Feature::SuperResolution);
    }
    ackee_upscale::dlss::probe(&adapter.get_info())
}

/// Whether Ray Reconstruction could run on `adapter`, as [`probe`] for DLSS.
pub(crate) fn probe_ray_reconstruction(
    adapter: &wgpu::Adapter,
) -> Result<(), ackee_upscale::UpscaleError> {
    #[cfg(windows)]
    if crate::streamline::answers() {
        use ackee_upscale::dlss::streamline;
        return streamline::supported(adapter, ackee_streamline::Feature::RayReconstruction);
    }
    ackee_upscale::dlss::DlssRayReconstruction::available(&adapter.get_info())
}

/// Whether `device` has what NGX needs of it: on Vulkan, every instance and device extension
/// NGX asks for; on D3D12, nothing. The reason names what is missing. Only called where DLSS
/// was asked for and the adapter could run it.
pub(crate) fn ngx_extensions_enabled(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        if crate::streamline::serves(device) {
            return Ok(());
        }
        windows::ngx_extensions_enabled(adapter, device)
    }
    #[cfg(not(windows))]
    {
        let _ = (adapter, device);
        Ok(())
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::CStr;
    use std::sync::{Mutex, MutexGuard};

    use ackee_upscale::dlss;

    use crate::caps::{RenderCaps, Tier, why};

    type Vulkan = wgpu::hal::api::Vulkan;

    /// Held by everything here that calls into the shim or creates an instance or device for
    /// NGX, so renderers created on several threads at once take turns.
    fn ngx_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Whether an adapter is one DLSS could run on through Vulkan: NVIDIA, Vulkan, the shim
    /// loadable, and the Full tier.
    fn vulkan_candidate(adapter: &wgpu::Adapter) -> bool {
        let info = adapter.get_info();
        info.backend == wgpu::Backend::Vulkan
            && info.vendor == dlss::NVIDIA_VENDOR
            && dlss::probe(&info).is_ok()
            && RenderCaps::detect(adapter).tier == Tier::Full
    }

    pub(super) fn create_instance(
        descriptor: impl Fn() -> wgpu::InstanceDescriptor,
    ) -> wgpu::Instance {
        let _ngx = ngx_lock();
        let wanted = descriptor();
        if !wanted.backends.contains(wgpu::Backends::VULKAN) || dlss::library().is_err() {
            return wgpu::Instance::new(wanted);
        }
        // The Vulkan instance for DLSS is made straight away and asked for the adapter the
        // renderer would pick, rather than a plain instance being made first to ask: a
        // throwaway instance made and dropped while other renderers are at work was what hung
        // several renderers made at once. Only where its adapter cannot run DLSS is it dropped
        // for the plain one.
        let dlss_instance = match dlss::create_vulkan_instance(&wanted) {
            Ok(instance) => instance,
            Err(error) => {
                tracing::warn!(
                    reason = why(&error),
                    "no Vulkan instance for DLSS; creating the usual one"
                );
                return wgpu::Instance::new(wanted);
            }
        };
        let adapter =
            pollster::block_on(dlss_instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            }));
        if adapter.is_ok_and(|adapter| vulkan_candidate(&adapter)) {
            tracing::info!("the Vulkan instance carries NGX's extensions for DLSS");
            return dlss_instance;
        }
        drop(dlss_instance);
        wgpu::Instance::new(wanted)
    }

    /// NGX's instance extensions the adapter's instance lacks.
    fn missing_instance_extensions(adapter: &wgpu::Adapter) -> Result<Vec<String>, String> {
        let wanted = dlss::vulkan_instance_extensions().map_err(|error| why(&error))?;
        // SAFETY: the adapter is only read for its instance's extension list, within this call.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }
            .ok_or_else(|| "the adapter is not a Vulkan adapter".to_owned())?;
        let enabled = hal.shared_instance().extensions();
        Ok(missing(&wanted, enabled))
    }

    fn missing(wanted: &[std::ffi::CString], enabled: &[&'static CStr]) -> Vec<String> {
        wanted
            .iter()
            .filter(|name| !enabled.contains(&name.as_c_str()))
            .map(|name| name.to_string_lossy().into_owned())
            .collect()
    }

    pub(super) fn request_device(
        adapter: &wgpu::Adapter,
        descriptor: &wgpu::DeviceDescriptor<'_>,
    ) -> Option<(wgpu::Device, wgpu::Queue)> {
        let _ngx = ngx_lock();
        if !vulkan_candidate(adapter) {
            return None;
        }
        // An instance made without NGX's extensions cannot run it whatever the device has, so
        // its device is made the usual way.
        if !missing_instance_extensions(adapter).is_ok_and(|missing| missing.is_empty()) {
            return None;
        }
        match dlss::request_vulkan_device(adapter, descriptor) {
            Ok(device) => {
                tracing::info!("the Vulkan device carries NGX's extensions for DLSS");
                Some(device)
            }
            Err(error) => {
                tracing::warn!(
                    reason = why(&error),
                    "no Vulkan device for DLSS; creating the usual one"
                );
                None
            }
        }
    }

    pub(super) fn ngx_device_extensions(adapter: &wgpu::Adapter) -> Vec<std::ffi::CString> {
        let _ngx = ngx_lock();
        if !vulkan_candidate(adapter)
            || !missing_instance_extensions(adapter).is_ok_and(|missing| missing.is_empty())
        {
            return Vec::new();
        }
        dlss::vulkan_device_extensions(adapter).unwrap_or_default()
    }

    pub(super) fn ngx_extensions_enabled(
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
    ) -> Result<(), String> {
        if adapter.get_info().backend != wgpu::Backend::Vulkan {
            return Ok(());
        }
        let _ngx = ngx_lock();
        // The device extensions are asked for through the adapter first: each hal guard holds
        // a lock that may not be taken twice.
        let wanted_device = dlss::vulkan_device_extensions(adapter).map_err(|error| why(&error))?;
        let wanted_instance = dlss::vulkan_instance_extensions().map_err(|error| why(&error))?;
        let mut absent = {
            // SAFETY: the device is only read for its extension lists, within this block.
            let hal = unsafe { device.as_hal::<Vulkan>() }
                .ok_or_else(|| "the device is not a Vulkan device".to_owned())?;
            let mut absent = missing(&wanted_instance, hal.shared_instance().extensions());
            absent.extend(missing(&wanted_device, hal.enabled_device_extensions()));
            absent
        };
        if absent.is_empty() {
            return Ok(());
        }
        absent.dedup();
        Err(format!(
            "the Vulkan instance or device was created without {} (a device from outside the \
             renderer, or DLSS allowed only after the renderer was made?)",
            absent.join(", ")
        ))
    }
}
