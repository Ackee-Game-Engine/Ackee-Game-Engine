//! ABI 1.51 engine functions (Phase 77): data layers switched from gameplay and the streaming
//! grid's cells, through the [`crate::WorldPartitionApi`] the engine installs, because the
//! layers and the grid live in `ackee_engine`. Without one each answers as for a scene with
//! no world partition.

use ackee_ecs::World;
use ackee_script_api::*;

use crate::ScriptHost;
use crate::api::HostState;

/// Runs `f` with the bridge the engine installed, or answers `default` without one.
fn with_partition<T>(
    state: &mut HostState,
    world: &mut World,
    default: T,
    f: impl FnOnce(&dyn crate::WorldPartitionApi, &mut World) -> T,
) -> T {
    match state
        .script_host()
        .and_then(ScriptHost::world_partition_api)
    {
        Some(api) => f(api, world),
        None => default,
    }
}

/// A world point as an array; `None` when it is not finite.
fn point(at: AckeeVec3) -> Option<[f32; 3]> {
    [at.x, at.y, at.z]
        .iter()
        .all(|v| v.is_finite())
        .then_some([at.x, at.y, at.z])
}

pub(crate) fn data_layer_set(
    state: &mut HostState,
    world: &mut World,
    name: &str,
    on: bool,
) -> bool {
    with_partition(state, world, false, |api, world| {
        api.set_data_layer(world, name, on)
    })
}

pub(crate) fn data_layer_get(state: &mut HostState, world: &mut World, name: &str) -> i32 {
    match with_partition(state, world, None, |api, world| api.data_layer(world, name)) {
        Some(true) => 1,
        Some(false) => 0,
        None => -1,
    }
}

pub(crate) fn grid_cell_state(
    state: &mut HostState,
    world: &mut World,
    layer: &str,
    position: AckeeVec3,
) -> i32 {
    let Some(at) = point(position) else {
        return ACKEE_GRID_CELL_NONE;
    };
    let cell = with_partition(state, world, None, |api, world| {
        api.grid_cell(world, layer, at)
    });
    match cell {
        None => ACKEE_GRID_CELL_NONE,
        Some(crate::GridCellState::Idle) => ACKEE_GRID_CELL_IDLE,
        Some(crate::GridCellState::Loading) => ACKEE_GRID_CELL_LOADING,
        Some(crate::GridCellState::Loaded) => ACKEE_GRID_CELL_LOADED,
        Some(crate::GridCellState::InWorld) => ACKEE_GRID_CELL_IN_WORLD,
    }
}

pub(crate) fn grid_ready_at(state: &mut HostState, world: &mut World, position: AckeeVec3) -> bool {
    let Some(at) = point(position) else {
        return false;
    };
    with_partition(state, world, true, |api, world| {
        api.grid_ready_at(world, at)
    })
}

pub(crate) fn grid_hold_clock(state: &mut HostState, world: &mut World) -> bool {
    with_partition(state, world, false, |api, world| api.grid_holding(world))
}
