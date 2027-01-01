//! Terrain tiles as fixed height field colliders.
//!
//! A terrain's tiles are added and removed one by one as the areas around streaming sources
//! change (the engine decides which tiles). Each tile is a rapier height field over the tile's
//! samples with the cells under its holes removed, owned by the terrain entity: contacts and
//! ray hits report that entity. A tile's trees are one more fixed collider, a compound of
//! capsules, that goes with the tile.

use ackee_core::math::{Quat, Vec3};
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

/// A tree's collider: an upright capsule standing on `base` (world space), `height` meters tall
/// including its caps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TreeCapsule {
    pub base: Vec3,
    pub radius: f32,
    pub height: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct TerrainTileRecord {
    pub collider: ColliderHandle,
    pub layer: String,
    /// The tile's trees, when it has any with colliders.
    pub trees: Option<ColliderHandle>,
    /// The friction its colliders currently have. Kept here so the weather can ask what a tile
    /// is wearing without reaching into rapier, and so that a tick which changes nothing costs
    /// one comparison.
    pub friction: f32,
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
        self.fresh.push(handle);
        self.terrain_tiles.insert(
            (terrain, tile),
            TerrainTileRecord {
                collider: handle,
                layer: surface.layer.clone(),
                trees: None,
                friction: surface.friction,
            },
        );
        Ok(())
    }

    /// Gives a terrain tile (whose height field is there) its tree colliders, replacing the ones
    /// it had; no capsules removes them.
    pub fn insert_terrain_trees(
        &mut self,
        terrain: Entity,
        tile: (u32, u32),
        capsules: &[TreeCapsule],
        surface: &TerrainSurface,
    ) -> Result<(), String> {
        if !self.terrain_tiles.contains_key(&(terrain, tile)) {
            return Err(format!(
                "terrain tile ({}, {}) has no height field for its trees",
                tile.0, tile.1
            ));
        }
        if let Some(bad) = capsules
            .iter()
            .find(|c| !(c.base.is_finite() && c.radius > 0.0 && c.height >= 2.0 * c.radius))
        {
            return Err(format!("a tree capsule is invalid: {bad:?}"));
        }
        if let Some(old) = self
            .terrain_tiles
            .get_mut(&(terrain, tile))
            .and_then(|record| record.trees.take())
        {
            self.entity_by_collider.remove(&old);
            self.world.remove_collider(old);
        }
        if capsules.is_empty() {
            return Ok(());
        }
        let parts = capsules
            .iter()
            .map(|capsule| {
                let half = capsule.height / 2.0;
                (
                    Pose::from_parts(capsule.base + Vec3::Y * half, Quat::IDENTITY),
                    SharedShape::capsule_y(half - capsule.radius, capsule.radius),
                )
            })
            .collect();
        let layer = self.layer_index(terrain, &surface.layer);
        // The friction the tile is wearing, which the weather may have lowered since it was
        // built; trees and ground on one tile are one surface.
        let friction = self
            .terrain_tiles
            .get(&(terrain, tile))
            .map_or(surface.friction, |record| record.friction);
        let collider = ColliderBuilder::new(SharedShape::compound(parts))
            .collision_groups(self.layers.groups(layer))
            .friction(friction)
            .restitution(surface.restitution)
            .active_events(ActiveEvents::COLLISION_EVENTS)
            .user_data(u128::from(terrain.to_bits()));
        let handle = self.world.insert_collider(collider, None);
        self.entity_by_collider.insert(handle, terrain);
        self.fresh.push(handle);
        if let Some(record) = self.terrain_tiles.get_mut(&(terrain, tile)) {
            record.trees = Some(handle);
        }
        Ok(())
    }

    /// The friction a terrain tile's colliders are wearing.
    pub fn terrain_tile_friction(&self, terrain: Entity, tile: (u32, u32)) -> Option<f32> {
        self.terrain_tiles
            .get(&(terrain, tile))
            .map(|record| record.friction)
    }

    /// Sets the friction of one terrain tile's ground and trees, and returns whether the tile
    /// is there.
    ///
    /// This is how wet ground gets slippery. It changes the collider rapier already has --
    /// nothing is rebuilt and no tile data is read, let alone written, so the terrain hash the
    /// network handshake compares is exactly what it was before it started raining.
    pub fn set_terrain_tile_friction(
        &mut self,
        terrain: Entity,
        tile: (u32, u32),
        friction: f32,
    ) -> bool {
        let friction = friction.max(0.0);
        let Some(record) = self.terrain_tiles.get_mut(&(terrain, tile)) else {
            return false;
        };
        record.friction = friction;
        let handles: Vec<ColliderHandle> = std::iter::once(record.collider)
            .chain(record.trees)
            .collect();
        for handle in handles {
            if let Some(collider) = self.world.colliders.get_mut(handle) {
                collider.set_friction(friction);
            }
        }
        true
    }

    /// Whether a terrain tile has tree colliders.
    pub fn has_terrain_trees(&self, terrain: Entity, tile: (u32, u32)) -> bool {
        self.terrain_tiles
            .get(&(terrain, tile))
            .is_some_and(|record| record.trees.is_some())
    }

    /// Removes a terrain tile's collider. Returns whether it was there.
    pub fn remove_terrain_tile(&mut self, terrain: Entity, tile: (u32, u32)) -> bool {
        match self.terrain_tiles.remove(&(terrain, tile)) {
            Some(record) => {
                for handle in std::iter::once(record.collider).chain(record.trees) {
                    self.entity_by_collider.remove(&handle);
                    self.world.remove_collider(handle);
                }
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

    /// Whether an entity is a terrain with tile colliders.
    pub(crate) fn is_terrain(&self, entity: Entity) -> bool {
        self.terrain_tiles.keys().any(|(e, _)| *e == entity)
    }

    /// Regroups terrain tiles after the collision layers change.
    pub(crate) fn regroup_terrain_tiles(&mut self) {
        let tiles: Vec<(Entity, ColliderHandle, String)> = self
            .terrain_tiles
            .iter()
            .flat_map(|((entity, _), record)| {
                std::iter::once(record.collider)
                    .chain(record.trees)
                    .map(|handle| (*entity, handle, record.layer.clone()))
            })
            .collect();
        for (entity, handle, layer) in tiles {
            let groups = self.layers.groups(self.layer_index(entity, &layer));
            if let Some(collider) = self.world.colliders.get_mut(handle) {
                collider.set_collision_groups(groups);
            }
        }
    }
}
