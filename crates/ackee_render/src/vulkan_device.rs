//! The renderer's Vulkan device where it needs extensions wgpu does not enable: RTX Mega
//! Geometry's cluster and partitioned acceleration structures ([`crate::mega_geometry`]) and
//! opacity micromaps ([`crate::opacity_micromap`]), with NGX's extensions beside them where
//! DLSS was asked for too.
//!
//! One place makes it, from the union of what was asked for and what the adapter offers, so a
//! renderer that asked for both gets one device with both rather than whichever path ran first.
//! Each extension is asked for, never assumed: a renderer that asked for none of them is made
//! by `request_device` (or the DLSS path) exactly as before.

use std::ffi::{CStr, c_void};
use std::sync::{Mutex, OnceLock};

use ash::vk;

type Vulkan = wgpu::hal::api::Vulkan;

pub(crate) const CLUSTER_EXTENSION: &CStr = c"VK_NV_cluster_acceleration_structure";
pub(crate) const PARTITIONED_EXTENSION: &CStr = c"VK_NV_partitioned_acceleration_structure";
pub(crate) const MICROMAP_EXTENSION: &CStr = c"VK_EXT_opacity_micromap";

// VK_NV_cluster_acceleration_structure (extension 570) and
// VK_NV_partitioned_acceleration_structure (571), which `ash` 0.38 predates.
pub(crate) const ST_CLUSTER_FEATURES: i32 = 1_000_569_000;
pub(crate) const ST_PARTITIONED_FEATURES: i32 = 1_000_570_000;

#[repr(C)]
pub(crate) struct ClusterFeatures {
    pub s_type: vk::StructureType,
    pub p_next: *mut c_void,
    pub cluster_acceleration_structure: vk::Bool32,
}

#[repr(C)]
pub(crate) struct PartitionedFeatures {
    pub s_type: vk::StructureType,
    pub p_next: *mut c_void,
    pub partitioned_acceleration_structure: vk::Bool32,
}

/// What a device is to be made with, beyond what wgpu enables.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub clusters: bool,
    pub partitioned: bool,
    pub micromaps: bool,
    /// `VK_NV_low_latency2`, for NVIDIA Reflex ([`crate::low_latency`]). It has no feature
    /// structure: the extension's name is all the device needs.
    pub low_latency: bool,
}

impl Wanted {
    fn any(self) -> bool {
        self.clusters || self.micromaps || self.low_latency
    }
}

/// Whether the adapter offers `VK_EXT_opacity_micromap` with its `micromap` feature.
pub(crate) fn offers_micromaps(adapter: &wgpu::Adapter) -> Result<(), String> {
    // SAFETY: the adapter is only read, within this call.
    let Some(hal) = (unsafe { adapter.as_hal::<Vulkan>() }) else {
        return Err("the adapter is not a Vulkan adapter".into());
    };
    let instance = hal.shared_instance().raw_instance();
    let physical = hal.raw_physical_device();
    // SAFETY: the physical device belongs to the instance.
    let extensions =
        unsafe { instance.enumerate_device_extension_properties(physical) }.unwrap_or_default();
    if !extensions
        .iter()
        .any(|extension| extension.extension_name_as_c_str() == Ok(MICROMAP_EXTENSION))
    {
        return Err("the driver does not offer VK_EXT_opacity_micromap".into());
    }
    let mut micromap = vk::PhysicalDeviceOpacityMicromapFeaturesEXT::default();
    let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut micromap);
    // SAFETY: the chain holds one live structure of an offered extension.
    unsafe { instance.get_physical_device_features2(physical, &mut features) };
    if micromap.micromap != vk::TRUE {
        return Err(
            "the driver offers VK_EXT_opacity_micromap without its micromap feature".into(),
        );
    }
    Ok(())
}

/// Whether `device` was made with `VK_EXT_opacity_micromap`.
pub(crate) fn has_micromaps(device: &wgpu::Device) -> bool {
    // SAFETY: the device is only read for its extension list, within this call.
    unsafe { device.as_hal::<Vulkan>() }.is_some_and(|hal| {
        hal.enabled_device_extensions()
            .contains(&MICROMAP_EXTENSION)
    })
}

/// wgpu-hal takes extension names as `&'static CStr`; NGX's arrive as `CString`s.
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

/// The device made with what `wanted` names (and NGX's extensions where DLSS was asked for),
/// or `None` where nothing is wanted or the device cannot be made, which asks for it the usual
/// way.
pub(crate) fn request_device(
    adapter: &wgpu::Adapter,
    desc: &wgpu::DeviceDescriptor<'_>,
    wanted: Wanted,
) -> Option<(wgpu::Device, wgpu::Queue)> {
    if !wanted.any() {
        return None;
    }
    // Where DLSS was asked for too, NGX's device extensions come along, or the device made
    // here would leave DLSS without them.
    let ngx: Vec<&'static CStr> = crate::dlss_device::ngx_device_extensions(adapter)
        .iter()
        .map(|name| intern(name))
        .collect();
    // The feature structures are chained into the device's create info by the callback and
    // read by `vkCreateDevice` after it returns, so they live here, outside it.
    let mut cluster_features = ClusterFeatures {
        s_type: vk::StructureType::from_raw(ST_CLUSTER_FEATURES),
        p_next: std::ptr::null_mut(),
        cluster_acceleration_structure: vk::TRUE,
    };
    let mut partitioned_features = PartitionedFeatures {
        s_type: vk::StructureType::from_raw(ST_PARTITIONED_FEATURES),
        p_next: std::ptr::null_mut(),
        partitioned_acceleration_structure: vk::TRUE,
    };
    let mut micromap_features =
        vk::PhysicalDeviceOpacityMicromapFeaturesEXT::default().micromap(true);
    let cluster_pointer: *mut ClusterFeatures = &raw mut cluster_features;
    let partitioned_pointer: *mut PartitionedFeatures = &raw mut partitioned_features;
    let micromap_pointer: *mut vk::PhysicalDeviceOpacityMicromapFeaturesEXT<'static> =
        (&raw mut micromap_features).cast();
    let features = desc.required_features;
    let open = {
        // SAFETY: the adapter opens a device that is handed straight back to wgpu (below), as
        // `create_device_from_hal` expects.
        let hal = unsafe { adapter.as_hal::<Vulkan>() }?;
        // Only the NGX extensions the device offers, as the DLSS path does.
        // SAFETY: the physical device belongs to the instance.
        let available = unsafe {
            hal.shared_instance()
                .raw_instance()
                .enumerate_device_extension_properties(hal.raw_physical_device())
        }
        .unwrap_or_default();
        let ngx: Vec<&'static CStr> = ngx
            .into_iter()
            .filter(|name| {
                available
                    .iter()
                    .any(|extension| extension.extension_name_as_c_str() == Ok(*name))
            })
            .collect();
        let adapter_hal = &*hal;
        let callback = move |args: wgpu::hal::vulkan::CreateDeviceCallbackArgs<'_, '_, '_>| {
            let mut names = Vec::new();
            if wanted.clusters {
                names.push(CLUSTER_EXTENSION);
                if wanted.partitioned {
                    names.push(PARTITIONED_EXTENSION);
                }
            }
            if wanted.micromaps {
                names.push(MICROMAP_EXTENSION);
            }
            if wanted.low_latency {
                names.push(crate::low_latency::vulkan::EXTENSION);
            }
            let ngx_added = !ngx.is_empty();
            names.extend(ngx);
            for name in names {
                if !args.extensions.contains(&name) {
                    args.extensions.push(name);
                }
            }
            if ngx_added {
                // As the DLSS path does: wgpu chose the features from its own extensions, and
                // NGX's bring buffer device address's.
                *args.device_features =
                    adapter_hal.physical_device_features(args.extensions, features);
            }
            // SAFETY: every structure outlives `vkCreateDevice` (they are the caller's locals)
            // and is the feature structure of an extension just enabled; each is chained in
            // front of what wgpu already chained.
            unsafe {
                let mut next = args.create_info.p_next.cast_mut();
                if wanted.micromaps {
                    (*micromap_pointer).p_next = next;
                    next = micromap_pointer.cast();
                }
                if wanted.clusters {
                    if wanted.partitioned {
                        (*partitioned_pointer).p_next = next;
                        next = partitioned_pointer.cast();
                    }
                    (*cluster_pointer).p_next = next;
                    next = cluster_pointer.cast();
                }
                args.create_info.p_next = next.cast_const();
            }
        };
        // SAFETY: the callback only adds extensions the physical device offers and their
        // feature structures; the features and limits are the caller's.
        unsafe {
            hal.open_with_callback(
                desc.required_features,
                &desc.required_limits,
                &desc.memory_hints,
                Some(Box::new(callback)),
            )
        }
        .map_err(|error| {
            tracing::warn!(%error, ?wanted, "no device with the extensions asked for; creating the usual one");
        })
        .ok()?
    };
    // SAFETY: the device was opened from this adapter with `desc`'s features.
    match unsafe { adapter.create_device_from_hal::<Vulkan>(open, desc) } {
        Ok(device) => {
            tracing::info!(
                ?wanted,
                "the Vulkan device carries the extensions asked for"
            );
            Some(device)
        }
        Err(error) => {
            tracing::warn!(%error, "wgpu could not adopt the device made with extensions");
            None
        }
    }
}
