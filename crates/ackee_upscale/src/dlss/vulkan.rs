//! Creating a wgpu Vulkan instance and device with the extensions NGX needs. wgpu enables only
//! the extensions it uses itself, and NGX's must be enabled when the instance and device are
//! created, so these go through wgpu-hal's creation callbacks and hand the results to wgpu.

use std::ffi::{CStr, CString, c_void};
use std::sync::{Mutex, OnceLock};

use ash::vk::Handle as _;

use super::shim;
use crate::UpscaleError;

type Vulkan = wgpu::hal::api::Vulkan;

fn load() -> Result<&'static shim::Shim, UpscaleError> {
    shim::load(&shim::search_directories())
}

/// wgpu-hal takes extension names as `&'static CStr`. The few NGX names are interned once for
/// the process.
fn intern(name: &CStr) -> &'static CStr {
    static NAMES: OnceLock<Mutex<Vec<&'static CStr>>> = OnceLock::new();
    let mut names = NAMES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(interned) = names.iter().find(|interned| **interned == name) {
        return interned;
    }
    let interned: &'static CStr = Box::leak(name.to_owned().into_boxed_c_str());
    names.push(interned);
    interned
}

pub(super) fn instance_extensions() -> Result<Vec<CString>, UpscaleError> {
    load()?.vulkan_instance_extensions()
}

pub(super) fn device_extensions(adapter: &wgpu::Adapter) -> Result<Vec<CString>, UpscaleError> {
    let shim = load()?;
    // SAFETY: the adapter is only read for its instance and physical device handles, which are
    // used within this call while the adapter is alive.
    let hal = unsafe { adapter.as_hal::<Vulkan>() }
        .ok_or_else(|| UpscaleError::Unavailable("the adapter is not a Vulkan adapter".into()))?;
    let instance = hal.shared_instance().raw_instance().handle().as_raw() as usize as *mut c_void;
    let physical_device = hal.raw_physical_device().as_raw() as usize as *mut c_void;
    // SAFETY: the instance and physical device are live and belong together.
    unsafe { shim.vulkan_device_extensions(instance, physical_device) }
}

pub(super) fn create_instance(
    desc: &wgpu::InstanceDescriptor,
) -> Result<wgpu::Instance, UpscaleError> {
    let wanted: Vec<&'static CStr> = instance_extensions()?
        .iter()
        .map(|name| intern(name))
        .collect();
    let hal_desc = wgpu::hal::InstanceDescriptor {
        name: "ackee",
        flags: desc.flags,
        memory_budget_thresholds: desc.memory_budget_thresholds,
        backend_options: desc.backend_options.clone(),
        telemetry: None,
        display: None,
    };
    let callback = move |args: wgpu::hal::vulkan::CreateInstanceCallbackArgs<'_, '_, '_>| {
        // SAFETY: enumerating instance extensions has no preconditions beyond a loaded entry.
        let available =
            unsafe { args.entry.enumerate_instance_extension_properties(None) }.unwrap_or_default();
        for name in &wanted {
            let offered = available
                .iter()
                .any(|extension| extension.extension_name_as_c_str() == Ok(*name));
            if offered && !args.extensions.contains(name) {
                args.extensions.push(name);
            }
        }
    };
    // SAFETY: the callback only adds extensions the loader offers, which is what wgpu-hal asks
    // of it.
    let hal_instance = unsafe {
        wgpu::hal::vulkan::Instance::init_with_callback(&hal_desc, Some(Box::new(callback)))
    }
    .map_err(|error| UpscaleError::Unavailable(format!("no Vulkan instance for DLSS: {error}")))?;
    // SAFETY: the instance was just created by wgpu-hal's Vulkan backend and is handed over
    // whole.
    Ok(unsafe { wgpu::Instance::from_hal::<Vulkan>(hal_instance) })
}

pub(super) fn request_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
) -> Result<(wgpu::Device, wgpu::Queue), UpscaleError> {
    let wanted: Vec<&'static CStr> = device_extensions(adapter)?
        .iter()
        .map(|name| intern(name))
        .collect();
    let open = {
        // SAFETY: the adapter is used to open a device that is handed straight back to wgpu
        // (below), as `create_device_from_hal` expects.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }.ok_or_else(|| {
            UpscaleError::Unavailable("the adapter is not a Vulkan adapter".into())
        })?;
        // SAFETY: the physical device belongs to the instance.
        let available = unsafe {
            hal.shared_instance()
                .raw_instance()
                .enumerate_device_extension_properties(hal.raw_physical_device())
        }
        .unwrap_or_default();
        let wanted: Vec<&'static CStr> = wanted
            .into_iter()
            .filter(|name| {
                available
                    .iter()
                    .any(|extension| extension.extension_name_as_c_str() == Ok(*name))
            })
            .collect();
        let features = desc.required_features;
        let adapter = &*hal;
        let callback = move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
            for name in wanted {
                if !args.extensions.contains(&name) {
                    args.extensions.push(name);
                }
            }
            // wgpu chose the device features from its own extensions; choosing again with
            // NGX's added turns on what they bring (VK_KHR_buffer_device_address's feature,
            // which NGX uses) and keeps everything wgpu turned on.
            *args.device_features = adapter.physical_device_features(args.extensions, features);
        };
        // SAFETY: the callback only adds extensions the physical device offers, and the
        // features and limits are the caller's, as `request_device` would pass them.
        unsafe {
            hal.open_with_callback(
                desc.required_features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(Box::new(callback)),
            )
        }
        .map_err(|error| {
            UpscaleError::Failed(format!("opening the Vulkan device failed: {error}"))
        })?
    };
    // SAFETY: the device was opened from this adapter with `desc`'s features.
    unsafe { adapter.create_device_from_hal::<Vulkan>(open, desc) }
        .map_err(|error| UpscaleError::Failed(format!("wgpu could not adopt the device: {error}")))
}
