//! ABI 1.38 engine functions (Phase 55): where the world's origin is, and gameplay's own
//! rebase. The origin lives in `ackee_scene::world_origin`; the rebase is a request the
//! engine carries out at the end of the frame (`ackee_engine::world_origin::rebase_to`).

use std::ffi::c_void;

use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::AckeeWorldOrigin;

use crate::api::{with_host, with_host_parallel_safe};
use crate::api_gameplay::requests;

pub(crate) unsafe extern "C" fn world_origin_get(
    host: *mut c_void,
    out: *mut AckeeWorldOrigin,
) -> bool {
    let origin = with_host_parallel_safe(host, None, |_, world| {
        world.resource::<WorldOrigin>().copied()
    })
    .unwrap_or_default();
    if !out.is_null() {
        // SAFETY: the module passes a writable origin or null.
        unsafe {
            out.write(AckeeWorldOrigin {
                x: origin.offset[0],
                y: origin.offset[1],
                z: origin.offset[2],
                epoch: origin.epoch,
            });
        }
    }
    origin.settings.is_some() || origin.moved()
}

pub(crate) unsafe extern "C" fn world_origin_rebase(
    host: *mut c_void,
    x: f64,
    y: f64,
    z: f64,
) -> bool {
    if ![x, y, z].iter().all(|v| v.is_finite()) {
        return false;
    }
    with_host(host, false, |_, world| {
        // In networked play the server moves the origin and clients follow it (ADR 0092,
        // Phase 55c): refused on a client, as the engine would.
        let role = world
            .resource::<ackee_net::NetRole>()
            .copied()
            .unwrap_or_default();
        if role == ackee_net::NetRole::Client {
            return false;
        }
        requests(world).world_origin = Some([x, y, z]);
        true
    })
}
