//! ABI 1.38 engine functions (Phase 55): where the world's origin is, and gameplay's own
//! rebase. The origin lives in `ackee_scene::world_origin`; the rebase is a request the
//! engine carries out at the end of the frame (`ackee_engine::world_origin::rebase_to`).

use crate::api::HostState;
use ackee_abi_core::OptOut;
use ackee_ecs::World;

use ackee_scene::world_origin::WorldOrigin;
use ackee_script_api::AckeeWorldOrigin;

use crate::api_gameplay::requests;

pub(crate) fn world_origin_get(
    _: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeeWorldOrigin>,
) -> bool {
    let origin = world.resource::<WorldOrigin>().copied().unwrap_or_default();
    out.set(AckeeWorldOrigin {
        x: origin.offset[0],
        y: origin.offset[1],
        z: origin.offset[2],
        epoch: origin.epoch,
    });
    origin.settings.is_some() || origin.moved()
}

pub(crate) fn world_origin_rebase(
    _: &mut HostState,
    world: &mut World,
    x: f64,
    y: f64,
    z: f64,
) -> bool {
    if ![x, y, z].iter().all(|v| v.is_finite()) {
        return false;
    }
    // In networked play the server moves the origin and clients follow it (ADR 0092, Phase
    // 55c): refused on a client, as the engine would.
    let role = world
        .resource::<ackee_net::NetRole>()
        .copied()
        .unwrap_or_default();
    if role == ackee_net::NetRole::Client {
        return false;
    }
    requests(world).world_origin = Some([x, y, z]);
    true
}
