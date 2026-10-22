//! ABI 1.34 engine functions (Phase 51): the biome under a point, and the points a terrain's
//! runtime scatter layers place (`ackee_terragen::runtime`).

use std::ffi::{c_char, c_void};

use ackee_core::math::Vec3;
use ackee_script_api::{AckeeScatterPoint, AckeeVec3};

use crate::api::with_host;
use crate::api_gameplay::{abi_vec3, text};

pub(crate) unsafe extern "C" fn terrain_biome_at(
    host: *mut c_void,
    x: f32,
    z: f32,
    name: *mut c_char,
    capacity: usize,
    length: *mut usize,
) -> i32 {
    if !x.is_finite() || !z.is_finite() {
        return -1;
    }
    let found = with_host(host, None, |_, world| {
        ackee_terragen::runtime::biome_at(world, x, z)
    });
    let Some((index, biome)) = found else {
        if !length.is_null() {
            // SAFETY: the module passes a writable length or null.
            unsafe { length.write(0) };
        }
        return -1;
    };
    let bytes = biome.as_bytes();
    if !name.is_null() {
        let n = bytes.len().min(capacity);
        // SAFETY: the module passes room for `capacity` bytes.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), name.cast::<u8>(), n) };
    }
    if !length.is_null() {
        // SAFETY: as above.
        unsafe { length.write(bytes.len()) };
    }
    i32::from(index)
}

pub(crate) unsafe extern "C" fn terrain_scatter_near(
    host: *mut c_void,
    layer: *const c_char,
    length: usize,
    center: AckeeVec3,
    radius: f32,
    out: *mut AckeeScatterPoint,
    capacity: u32,
) -> u32 {
    // SAFETY: the module passes a valid string.
    let Some(layer) = (unsafe { text(layer, length) }) else {
        return 0;
    };
    if !radius.is_finite() || radius <= 0.0 {
        return 0;
    }
    let center = Vec3::new(center.x, center.y, center.z);
    let points = with_host(host, Vec::new(), |_, world| {
        ackee_terragen::runtime::scatter_near(world, layer, center, radius)
    });
    if !out.is_null() {
        for (i, point) in points.iter().take(capacity as usize).enumerate() {
            // SAFETY: the module passes room for `capacity` points.
            unsafe {
                out.add(i).write(AckeeScatterPoint {
                    position: abi_vec3(point.position),
                    yaw: point.yaw,
                    scale: point.scale,
                });
            }
        }
    }
    u32::try_from(points.len()).unwrap_or(u32::MAX)
}
