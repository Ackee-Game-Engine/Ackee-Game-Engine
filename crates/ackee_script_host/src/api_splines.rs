//! ABI 1.51 engine functions (Phase 78b): an entity's spline at run time, through the
//! [`crate::SplineApi`] the engine installs, because the curve is a component of
//! `ackee_engine`'s. Without one every entity answers as one without a spline.

use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::HostState;
use crate::{ScriptHost, SplineFrame, from_abi_entity};

/// Runs `f` with the bridge the engine installed, or answers `None` without one.
fn with_splines<T>(
    state: &mut HostState,
    world: &mut World,
    f: impl FnOnce(&dyn crate::SplineApi, &World) -> Option<T>,
) -> Option<T> {
    state
        .script_host()
        .and_then(ScriptHost::spline_api)
        .and_then(|api| f(api, world))
}

fn v3([x, y, z]: [f32; 3]) -> AckeeVec3 {
    AckeeVec3 { x, y, z }
}

/// A frame as the ABI carries it.
pub(crate) fn spline_frame(frame: SplineFrame) -> AckeeSplineFrame {
    AckeeSplineFrame {
        position: v3(frame.position),
        forward: v3(frame.forward),
        right: v3(frame.right),
        up: v3(frame.up),
    }
}

pub(crate) fn spline_sample(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    distance: f32,
    out: ackee_abi_core::OptOut<'_, AckeeSplineFrame>,
) -> bool {
    if !distance.is_finite() {
        return false;
    }
    let entity = from_abi_entity(entity);
    let Some(frame) = with_splines(state, world, |api, world| {
        api.sample(world, entity, distance)
    }) else {
        return false;
    };
    out.set(spline_frame(frame));
    true
}

pub(crate) fn spline_length(state: &mut HostState, world: &mut World, entity: AckeeEntity) -> f32 {
    let entity = from_abi_entity(entity);
    with_splines(state, world, |api, world| api.length(world, entity)).unwrap_or(-1.0)
}

pub(crate) fn spline_nearest(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
    point: AckeeVec3,
) -> f32 {
    let point = [point.x, point.y, point.z];
    if !point.iter().all(|v| v.is_finite()) {
        return -1.0;
    }
    let entity = from_abi_entity(entity);
    with_splines(state, world, |api, world| api.nearest(world, entity, point)).unwrap_or(-1.0)
}
