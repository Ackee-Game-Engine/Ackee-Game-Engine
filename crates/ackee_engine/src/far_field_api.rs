//! The engine behind the ABI 1.51 far field calls (Phase 77): data layers
//! ([`crate::data_layers`]) and the streaming grid ([`crate::world_grid::WorldGrid`]), reached
//! by gameplay through `ackee_script_host`'s [`WorldPartitionApi`].
//!
//! The host carries the world's points, relative to a moved origin as every other ABI position
//! is; the grid's cells are in absolute metres, so each point goes through
//! [`WorldOrigin`](ackee_scene::world_origin::WorldOrigin) first.

use ackee_core::math::Vec3;
use ackee_ecs::World;
use ackee_script_host::{GridCellState, ScriptHost, WorldPartitionApi};

use crate::world_grid::{CellState, WorldGrid};

/// Data layers and the streaming grid, as the ABI reaches them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EngineWorldPartition;

/// Gives `host` the bridge, unless something has already installed one.
pub fn install(host: &mut ScriptHost) {
    if host.world_partition_api().is_none() {
        host.set_world_partition_api(Some(Box::new(EngineWorldPartition)));
    }
}

/// A point of the world as the grid measures it: absolute, on the ground plane.
fn absolute(world: &World, at: [f32; 3]) -> (f32, f32) {
    let p = Vec3::from_array(at);
    match world
        .resource::<ackee_scene::world_origin::WorldOrigin>()
        .filter(|o| o.moved())
    {
        Some(origin) => {
            let [x, _, z] = origin.absolute(p);
            (x as f32, z as f32)
        }
        None => (p.x, p.z),
    }
}

impl WorldPartitionApi for EngineWorldPartition {
    fn data_layer(&self, world: &World, name: &str) -> Option<bool> {
        crate::data_layers::requested_or_active(world, name)
    }

    fn set_data_layer(&self, world: &mut World, name: &str, on: bool) -> bool {
        crate::data_layers::request_switch(world, name, on)
    }

    fn grid_cell(&self, world: &World, layer: &str, at: [f32; 3]) -> Option<GridCellState> {
        let grid = world.resource::<WorldGrid>()?;
        let (x, z) = absolute(world, at);
        Some(match grid.cell_at(layer, x, z)? {
            None => GridCellState::Idle,
            Some(CellState::Loading) => GridCellState::Loading,
            Some(CellState::Loaded) => GridCellState::Loaded,
            Some(CellState::Added { .. }) => GridCellState::InWorld,
        })
    }

    fn grid_ready_at(&self, world: &World, at: [f32; 3]) -> bool {
        let (x, z) = absolute(world, at);
        world
            .resource::<WorldGrid>()
            .is_none_or(|grid| grid.ready_at(x, z))
    }

    fn grid_holding(&self, world: &World) -> bool {
        world
            .resource::<WorldGrid>()
            .is_some_and(|grid| grid.stats.held)
    }
}
