//! 2D (ABI 1.39, Phase 58): bodies in the plane, rays and characters through the scene's 2D
//! physics, tiles of a tilemap, 2D skeletons and 2D lights.
//!
//! The plane is the world's XY: x right, y up, angles counter-clockwise. A tilemap's cells
//! are `(x, y)` with rows growing downward from its entity.

use ackee_script_api::*;

use crate::{Context, Entity, RayHit, Vec2, Vec3};

/// What [`Context::move_character_2d`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Move2d {
    /// The entity is a 2D character and moved.
    pub moved: bool,
    /// It stands on something after the move.
    pub grounded: bool,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.39 calls.
    pub fn has_2d(&self) -> bool {
        self.api().abi_minor >= ACKEE_TWO_D_MINOR
    }

    /// A 2D body's velocity: metres a second, and its turn in radians a second.
    pub fn body2d_velocity(&self, entity: Entity) -> Option<(Vec2, f32)> {
        if !self.has_2d() {
            return None;
        }
        let mut out = AckeeVec3::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().body2d_velocity)(self.raw.host, entity.0, &mut out) };
        found.then(|| (Vec2::new(out.x, out.y), out.z))
    }

    /// Sets a 2D body's velocity.
    pub fn set_body2d_velocity(&mut self, entity: Entity, linear: Vec2, angular: f32) -> bool {
        let velocity = AckeeVec3 {
            x: linear.x,
            y: linear.y,
            z: angular,
        };
        // SAFETY: the vector is readable.
        self.has_2d()
            && unsafe { (self.api().body2d_set_velocity)(self.raw.host, entity.0, &velocity) }
    }

    /// Pushes a 2D body by an impulse through its centre.
    pub fn body2d_impulse(&mut self, entity: Entity, impulse: Vec2) -> bool {
        // SAFETY: plain values.
        self.has_2d()
            && unsafe { (self.api().body2d_impulse)(self.raw.host, entity.0, impulse.x, impulse.y) }
    }

    /// The first 2D collider a ray in the plane hits, skipping `exclude`'s body. A tilemap's
    /// outline answers with the tilemap's entity.
    pub fn raycast_2d(
        &self,
        origin: Vec2,
        direction: Vec2,
        max_distance: f32,
        exclude: Option<Entity>,
    ) -> Option<RayHit> {
        if !self.has_2d() {
            return None;
        }
        let mut out = AckeeRayHit::default();
        // SAFETY: `out` is writable.
        let hit = unsafe {
            (self.api().raycast_2d)(
                self.raw.host,
                origin.x,
                origin.y,
                direction.x,
                direction.y,
                max_distance,
                exclude.map_or_else(AckeeEntity::default, |e| e.0),
                &mut out,
            )
        };
        hit.then(|| RayHit {
            entity: Entity(out.entity),
            distance: out.distance,
            point: Vec3::new(out.point.x, out.point.y, 0.0),
            normal: Vec3::new(out.normal.x, out.normal.y, 0.0),
        })
    }

    /// Moves a 2D character by this much against the world, sliding along what it meets.
    pub fn move_character_2d(&mut self, entity: Entity, translation: Vec2) -> Move2d {
        if !self.has_2d() {
            return Move2d::default();
        }
        // SAFETY: plain values.
        let answer = unsafe {
            (self.api().character2d_move)(self.raw.host, entity.0, translation.x, translation.y)
        };
        Move2d {
            moved: answer & ACKEE_MOVE2D_MOVED != 0,
            grounded: answer & ACKEE_MOVE2D_GROUNDED != 0,
        }
    }

    /// The tile at a cell of a layer of the entity's tilemap; `None` when it is empty.
    pub fn tile(&self, entity: Entity, layer: &str, x: i32, y: i32) -> Option<u32> {
        if !self.has_2d() {
            return None;
        }
        // SAFETY: `layer` is valid for its length.
        let tile = unsafe {
            (self.api().tile_get)(
                self.raw.host,
                entity.0,
                layer.as_ptr().cast(),
                layer.len(),
                x,
                y,
            )
        };
        (tile != ACKEE_NO_TILE).then_some(tile)
    }

    /// Sets a cell; `None` empties it and lets its terrain neighbours retile.
    pub fn set_tile(
        &mut self,
        entity: Entity,
        layer: &str,
        x: i32,
        y: i32,
        tile: Option<u32>,
    ) -> bool {
        // SAFETY: `layer` is valid for its length.
        self.has_2d()
            && unsafe {
                (self.api().tile_set)(
                    self.raw.host,
                    entity.0,
                    layer.as_ptr().cast(),
                    layer.len(),
                    x,
                    y,
                    tile.unwrap_or(ACKEE_NO_TILE),
                )
            }
    }

    /// Paints a cell with a terrain of the map's tile set, retiling it and its neighbours.
    pub fn paint_terrain(
        &mut self,
        entity: Entity,
        layer: &str,
        terrain: &str,
        x: i32,
        y: i32,
    ) -> bool {
        // SAFETY: both names are valid for their lengths.
        self.has_2d()
            && unsafe {
                (self.api().tile_paint_terrain)(
                    self.raw.host,
                    entity.0,
                    layer.as_ptr().cast(),
                    layer.len(),
                    terrain.as_ptr().cast(),
                    terrain.len(),
                    x,
                    y,
                )
            }
    }

    /// Plays a clip of the entity's 2D skeleton from its start.
    pub fn play_skeleton_2d(&mut self, entity: Entity, clip: &str) -> bool {
        // SAFETY: `clip` is valid for its length.
        self.has_2d()
            && unsafe {
                (self.api().skeleton2d_play)(
                    self.raw.host,
                    entity.0,
                    clip.as_ptr().cast(),
                    clip.len(),
                )
            }
    }

    /// Sets a 2D light's colour (linear RGB), intensity and radius.
    pub fn set_light_2d(
        &mut self,
        entity: Entity,
        color: Vec3,
        intensity: f32,
        radius: f32,
    ) -> bool {
        let color = AckeeVec3 {
            x: color.x,
            y: color.y,
            z: color.z,
        };
        // SAFETY: the colour is readable.
        self.has_2d()
            && unsafe {
                (self.api().light2d_set)(self.raw.host, entity.0, &color, intensity, radius)
            }
    }
}
