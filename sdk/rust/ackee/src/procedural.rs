//! Runtime procedural volumes from gameplay (ABI 1.51, Phases 79c and 79d): the cells a volume
//! holds, the cells to hold instead of those round the streaming sources, the instances near a
//! point, an instance's point key (what per-instance state is kept by across a cell being made
//! again) and removing an instance for good.
//!
//! On an older host every call answers as for an entity that is not a runtime volume.

use ackee_script_api::*;

use crate::{Context, Entity, Vec3};

/// A cell a runtime volume holds ([`Context::procedural_cells`]) and the hash of what it made,
/// the same on every machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ProceduralCell {
    pub cell: (i32, i32),
    pub hash: u64,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.51 procedural calls.
    pub fn has_procedural(&self) -> bool {
        self.api().abi_minor >= ACKEE_PROCEDURAL_MINOR
    }

    /// The cells the runtime volume `volume` holds now, in cell order; empty for an entity that
    /// is not one and on an older host.
    pub fn procedural_cells(&self, volume: Entity) -> Vec<ProceduralCell> {
        if !self.has_procedural() {
            return Vec::new();
        }
        let mut cells = vec![AckeeProceduralCell::default(); 16];
        loop {
            let count = host_call!(
                self,
                procedural_cells,
                volume.0,
                cells.as_mut_ptr(),
                cells.len() as u32
            ) as usize;
            if count <= cells.len() {
                cells.truncate(count);
                break;
            }
            cells.resize(count, AckeeProceduralCell::default());
        }
        cells
            .into_iter()
            .map(|c| ProceduralCell {
                cell: (c.cell.x, c.cell.z),
                hash: c.hash,
            })
            .collect()
    }

    /// Gives the runtime volume the cells to hold, in the order to make them, in place of the
    /// cells round the streaming sources (from the end of the frame). False for an entity that is
    /// not one, in a parallel tick, and on an older host.
    pub fn request_procedural_cells(&mut self, volume: Entity, cells: &[(i32, i32)]) -> bool {
        if !self.has_procedural() {
            return false;
        }
        let cells: Vec<AckeeCellXZ> = cells.iter().map(|&(x, z)| AckeeCellXZ { x, z }).collect();
        host_call!(
            self,
            procedural_request_cells,
            volume.0,
            cells.as_ptr(),
            cells.len() as u32
        )
    }

    /// Hands the runtime volume back to the streaming sources. False for an entity that is not
    /// one, in a parallel tick, and on an older host.
    pub fn follow_streaming_sources(&mut self, volume: Entity) -> bool {
        self.has_procedural() && host_call!(self, procedural_follow_sources, volume.0)
    }

    /// The instances the runtime volume has spawned within `radius` metres of `center`, nearest
    /// first; empty for an entity that is not one and on an older host.
    pub fn procedural_near(&self, volume: Entity, center: Vec3, radius: f32) -> Vec<Entity> {
        if !self.has_procedural() {
            return Vec::new();
        }
        let center = AckeeVec3 {
            x: center.x,
            y: center.y,
            z: center.z,
        };
        let mut found = vec![AckeeEntity::default(); 32];
        loop {
            let count = host_call!(
                self,
                procedural_instances_near,
                volume.0,
                center,
                radius,
                found.as_mut_ptr(),
                found.len() as u32
            ) as usize;
            if count <= found.len() {
                found.truncate(count);
                break;
            }
            found.resize(count, AckeeEntity::default());
        }
        found.into_iter().map(Entity).collect()
    }

    /// The key of the point a generated instance stands on (the `#<key>` of its name); `None` for
    /// an entity that is not one and on an older host.
    pub fn procedural_key(&self, entity: Entity) -> Option<u64> {
        if !self.has_procedural() {
            return None;
        }
        let key = host_call!(self, procedural_point_key, entity.0);
        (key != 0).then_some(key)
    }

    /// Removes the instance `key` from the runtime volume for good (the cell made again leaves
    /// it out); the instance is despawned at the end of the frame if its cell is held. False for
    /// an entity that is not one, key 0, in a parallel tick, and on an older host.
    pub fn procedural_remove(&mut self, volume: Entity, key: u64) -> bool {
        self.has_procedural() && host_call!(self, procedural_remove, volume.0, key)
    }
}
