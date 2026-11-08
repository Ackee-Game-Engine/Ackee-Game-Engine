//! ABI 1.51 engine functions (Phases 79c and 79d, ADR 0114): runtime procedural volumes from
//! gameplay, through the [`crate::ProceduralApi`] the engine installs, because the volumes and
//! the cells they make are components of `ackee_engine`'s. Without one every entity answers as
//! one that is not a runtime volume.

use ackee_abi_core::SliceOut;
use ackee_ecs::World;
use ackee_script_api::*;

use crate::api::HostState;
use crate::{ProceduralApi, ScriptHost, from_abi_entity, to_abi_entity};

/// Runs `f` with the bridge the engine installed, or answers `None` without one.
fn with_procedural<T>(
    state: &mut HostState,
    world: &mut World,
    f: impl FnOnce(&dyn ProceduralApi, &mut World) -> Option<T>,
) -> Option<T> {
    let api = state.script_host().and_then(ScriptHost::procedural_api)?;
    f(api, world)
}

/// Puts as many of `items` as fit into `out`; answers how many there are.
fn put_all<T: Copy>(out: &SliceOut<'_, T>, items: &[T]) -> u32 {
    for (index, item) in items.iter().enumerate() {
        if !out.set(index, *item) {
            break;
        }
    }
    u32::try_from(items.len()).unwrap_or(u32::MAX)
}

pub(crate) fn procedural_cells(
    state: &mut HostState,
    world: &mut World,
    volume: AckeeEntity,
    out: SliceOut<'_, AckeeProceduralCell>,
) -> u32 {
    let volume = from_abi_entity(volume);
    let Some(cells) = with_procedural(state, world, |api, world| api.cells(world, volume)) else {
        return 0;
    };
    let cells: Vec<AckeeProceduralCell> = cells
        .into_iter()
        .map(|((x, z), hash)| AckeeProceduralCell {
            cell: AckeeCellXZ { x, z },
            hash,
        })
        .collect();
    put_all(&out, &cells)
}

/// The cells as the engine takes them, for the row and for the graph node.
pub(crate) fn request_cells(
    state: &mut HostState,
    world: &mut World,
    volume: AckeeEntity,
    cells: Option<Vec<(i32, i32)>>,
) -> bool {
    let volume = from_abi_entity(volume);
    with_procedural(state, world, |api, world| {
        Some(api.request_cells(world, volume, cells))
    })
    .unwrap_or(false)
}

pub(crate) fn procedural_request_cells(
    state: &mut HostState,
    world: &mut World,
    volume: AckeeEntity,
    cells: &[AckeeCellXZ],
) -> bool {
    let cells = cells.iter().map(|c| (c.x, c.z)).collect();
    request_cells(state, world, volume, Some(cells))
}

pub(crate) fn procedural_follow_sources(
    state: &mut HostState,
    world: &mut World,
    volume: AckeeEntity,
) -> bool {
    request_cells(state, world, volume, None)
}

pub(crate) fn procedural_instances_near(
    state: &mut HostState,
    world: &mut World,
    volume: AckeeEntity,
    center: AckeeVec3,
    radius: f32,
    out: SliceOut<'_, AckeeEntity>,
) -> u32 {
    let center = [center.x, center.y, center.z];
    if !center.iter().all(|v| v.is_finite()) || !radius.is_finite() {
        return 0;
    }
    let volume = from_abi_entity(volume);
    let Some(near) = with_procedural(state, world, |api, world| {
        api.instances_near(world, volume, center, radius)
    }) else {
        return 0;
    };
    let near: Vec<AckeeEntity> = near.into_iter().map(to_abi_entity).collect();
    put_all(&out, &near)
}

pub(crate) fn procedural_point_key(
    state: &mut HostState,
    world: &mut World,
    entity: AckeeEntity,
) -> u64 {
    let entity = from_abi_entity(entity);
    with_procedural(state, world, |api, world| api.point_key(world, entity)).unwrap_or(0)
}

pub(crate) fn procedural_remove(
    state: &mut HostState,
    world: &mut World,
    volume: AckeeEntity,
    key: u64,
) -> bool {
    if key == 0 {
        return false;
    }
    let volume = from_abi_entity(volume);
    let Some(instance) = with_procedural(state, world, |api, world| api.remove(world, volume, key))
    else {
        return false;
    };
    // Despawned with everything a script's despawn gives back, at the end of the callbacks.
    if let Some(instance) = instance {
        crate::api::despawn(state, world, to_abi_entity(instance));
    }
    true
}
