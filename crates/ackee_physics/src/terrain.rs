//! Terrain tiles as fixed height field colliders.
//!
//! A terrain's tiles are added and removed one by one as the areas around streaming sources
//! change (the engine decides which tiles). Each tile is a rapier height field over the tile's
//! samples with the cells under its holes removed, owned by the terrain entity: contacts and
//! ray hits report that entity.

use ackee_core::math::Vec3;
use ackee_ecs::Entity;
use rapier3d::parry::shape::{HeightField, HeightFieldCellStatus, HeightFieldFlags};
use rapier3d::parry::utils::Array2;
use rapier3d::prelude::*;

use crate::Physics;

/// A terrain tile's heights and holes.
#[derive(Debug, Clone, Copy)]
pub struct TerrainTileShape<'a> {
    /// `resolution` × `resolution` samples, row by row from −Z, each from 0 (the terrain's base)
    /// to 65535 (`height_scale` above it).
    pub heights: &'a [u16],
    /// Samples along each side (at least 2).
    pub resolution: usize,
    /// One bit per cell, row by row (`(resolution − 1)²` cells, least significant bit first):
    /// set for holes.
    pub holes: &'a [u8],
    /// The tile's size along X and Z in meters.
    pub size: f32,
    pub height_scale: f32,
    /// The world position of the tile's center at the terrain's base height.
    pub center: Vec3,
}

/// How a terrain's tiles collide.
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainSurface {
    pub friction: f32,
    pub restitution: f32,
    /// The collision layer, by name.
    pub layer: String,
}

impl Default for TerrainSurface {
    fn default() -> Self {
        Self {
            friction: 0.7,
            restitution: 0.0,
            layer: crate::DEFAULT_LAYER.to_owned(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct TerrainTileRecord {
    pub collider: ColliderHandle,
    pub layer: String,
}

impl Physics {
    /// Adds tile `tile` of the terrain entity `terrain` as a fixed height field (replacing the
    /// tile if it is already there). Ray casts hit it after the next step.
    pub fn insert_terrain_tile(
        &mut self,
        terrain: Entity,
        tile: (u32, u32),
        shape: &TerrainTileShape<'_>,
        surface: &TerrainSurface,
    ) -> Result<(), String> {
        let n = shape.resolution;
        if n < 2 || shape.heights.len() != n * n {
            return Err(format!(
                "a terrain tile of {n} × {n} samples needs {} heights, not {}",
                n * n,
                shape.heights.len()
            ));
        }
        let cells = (n - 1) * (n - 1);
        if shape.holes.len() != cells.div_ceil(8) {
            return Err(format!(
                "a terrain tile of {cells} cells needs {} hole bytes, not {}",
                cells.div_ceil(8),
                shape.holes.len()
            ));
        }
        if !(shape.size.is_finite()
            && shape.size > 0.0
            && shape.height_scale.is_finite()
            && shape.center.is_finite())
        {
            return Err(
                "a terrain tile needs a positive size, a finite height scale and a finite center"
                    .into(),
            );
        }
        self.remove_terrain_tile(terrain, tile);
        // Rows advance along Z and columns along X; the array is stored column by column.
        let mut data = vec![0.0; n * n];
        for row in 0..n {
            for column in 0..n {
                data[row + column * n] = f32::from(shape.heights[row * n + column]) / 65535.0;
            }
        }
        let mut field = HeightField::with_flags(
            Array2::new(n, n, data),
            Vec3::new(shape.size, shape.height_scale, shape.size),
            HeightFieldFlags::FIX_INTERNAL_EDGES,
        );
        let cell_columns = n - 1;
        for cell in 0..cells {
            if shape.holes[cell / 8] & (1 << (cell % 8)) != 0 {
                field.set_cell_status(
                    cell / cell_columns,
                    cell % cell_columns,
                    HeightFieldCellStatus::CELL_REMOVED,
                );
            }
        }
        let layer = self.layer_index(terrain, &surface.layer);
        let collider = ColliderBuilder::new(SharedShape::new(field))
            .translation(shape.center)
            .collision_groups(self.layers.groups(layer))
            .friction(surface.friction)
            .restitution(surface.restitution)
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .user_data(u128::from(terrain.to_bits()));
        let handle = self.world.insert_collider(collider, None);
        self.entity_by_collider.insert(handle, terrain);
        self.terrain_tiles.insert(
            (terrain, tile),
            TerrainTileRecord {
                collider: handle,
                layer: surface.layer.clone(),
            },
        );
        Ok(())
    }

    /// Removes a terrain tile's collider. Returns whether it was there.
    pub fn remove_terrain_tile(&mut self, terrain: Entity, tile: (u32, u32)) -> bool {
        match self.terrain_tiles.remove(&(terrain, tile)) {
            Some(record) => {
                self.entity_by_collider.remove(&record.collider);
                self.world.remove_collider(record.collider);
                true
            }
            None => false,
        }
    }

    /// The tiles of a terrain that have colliders, sorted.
    pub fn terrain_tiles(&self, terrain: Entity) -> Vec<(u32, u32)> {
        let mut tiles: Vec<(u32, u32)> = self
            .terrain_tiles
            .keys()
            .filter(|(entity, _)| *entity == terrain)
            .map(|(_, tile)| *tile)
            .collect();
        tiles.sort_unstable();
        tiles
    }

    /// Removes every tile of a terrain.
    pub fn remove_terrain(&mut self, terrain: Entity) {
        for tile in self.terrain_tiles(terrain) {
            self.remove_terrain_tile(terrain, tile);
        }
    }

    /// Every terrain entity with tile colliders.
    pub fn terrain_entities(&self) -> Vec<Entity> {
        let mut entities: Vec<Entity> = self.terrain_tiles.keys().map(|(e, _)| *e).collect();
        entities.sort_unstable_by_key(|e| e.to_bits());
        entities.dedup();
        entities
    }

    /// Regroups terrain tiles after the collision layers change.
    pub(crate) fn regroup_terrain_tiles(&mut self) {
        let tiles: Vec<(Entity, ColliderHandle, String)> = self
            .terrain_tiles
            .iter()
            .map(|((entity, _), record)| (*entity, record.collider, record.layer.clone()))
            .collect();
        for (entity, handle, layer) in tiles {
            let groups = self.layers.groups(self.layer_index(entity, &layer));
            if let Some(collider) = self.world.colliders.get_mut(handle) {
                collider.set_collision_groups(groups);
            }
        }
    }
}
