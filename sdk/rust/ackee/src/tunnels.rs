//! Holes in terrain, tunnels and the underground view (ABI 1.60, ADR 0160).
//!
//! - [`Context::terrain_tunnel_create`] takes the path of a road or a railway and a radius, and
//!   makes the tunnel wherever the path runs into a hill: the openings, a lined tube with a
//!   collider, and a frame round each opening. It answers an entity, which the
//!   [`Tunnel`](crate::Tunnel) query term finds.
//! - [`Context::terrain_cut_holes`] takes the ground away in a circle, for a shaft, a cellar or
//!   an entrance of the game's own.
//! - [`Context::terrain_set_xray`] shows what is under the ground.
//!
//! As with the other terraforming calls, height queries answer with the new ground at once,
//! drawing and colliders follow at the end of the frame. Saves keep them where the project sets
//! `[game] save_world_edits`; elsewhere a game keeps the paths it dug and digs them again. On an older host every call answers `false`
//! or `None` and does nothing.

use ackee_script_api::*;

use crate::{Context, Entity, MaterialRef, Vec3};

fn raw(v: Vec3) -> AckeeVec3 {
    AckeeVec3 {
        x: v.x,
        y: v.y,
        z: v.z,
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.60 holes, tunnels and underground view.
    pub fn has_tunnels(&self) -> bool {
        self.api().abi_minor >= ACKEE_TUNNELS_MINOR
    }

    /// Takes the ground away in a circle: not drawn, not collided with, and no height there.
    /// Its trees and grass go. True when a cell changed.
    pub fn terrain_cut_holes(&mut self, center: Vec3, radius: f32) -> bool {
        self.has_tunnels() && host_call!(self, terrain_cut_holes, raw(center), radius)
    }

    /// Gives the ground back in a circle, at the height it had. Trees and grass stay gone. True
    /// when a cell changed.
    pub fn terrain_fill_holes(&mut self, center: Vec3, radius: f32) -> bool {
        self.has_tunnels() && host_call!(self, terrain_fill_holes, raw(center), radius)
    }

    /// Whether a point is over a hole, with no ground of any terrain there: what tells a hole
    /// from a point off the map, where [`Context::terrain_height_at`] has nothing either.
    pub fn terrain_is_hole_at(&self, x: f32, z: f32) -> bool {
        self.has_tunnels() && host_call!(self, terrain_is_hole_at, x, z)
    }

    /// Builds a tunnel along `points`, the middle of its floor, `2 * radius` wide and
    /// `1.5 * radius` tall, wherever the path runs into a hillside. `materials` are the lining's,
    /// the floor's and the outside's, concrete where there are fewer. It has a collider; see
    /// [`Context::terrain_tunnel_create_with`] for one without.
    ///
    /// `None` for fewer than 2 points or more than 4,096, a stretch steeper than one in one, a
    /// value that is not finite, a path no hill covers, in a parallel tick, and on an older host.
    pub fn terrain_tunnel_create(
        &mut self,
        points: &[Vec3],
        radius: f32,
        materials: &[MaterialRef],
    ) -> Option<Entity> {
        self.terrain_tunnel_create_with(points, radius, materials, true)
    }

    /// [`Context::terrain_tunnel_create`], saying whether the tunnel has a collider.
    pub fn terrain_tunnel_create_with(
        &mut self,
        points: &[Vec3],
        radius: f32,
        materials: &[MaterialRef],
        collider: bool,
    ) -> Option<Entity> {
        if !self.has_tunnels() {
            return None;
        }
        let path: Vec<AckeeVec3> = points.iter().copied().map(raw).collect();
        let materials: Vec<u32> = materials.iter().map(|m| m.0).collect();
        let flags = match collider {
            true => 0,
            false => ACKEE_TUNNEL_NO_COLLIDER,
        };
        let entity = host_call!(
            self,
            terrain_tunnel_create,
            path.as_ptr(),
            u32::try_from(path.len()).ok()?,
            radius,
            materials.as_ptr(),
            u32::try_from(materials.len()).ok()?,
            flags
        );
        (entity != AckeeEntity::default()).then_some(Entity(entity))
    }

    /// Removes a tunnel and fills the openings it cut, but not a hole that was there before it or
    /// that another tunnel needs. Despawning its entity does the same. False for an entity that
    /// is no tunnel.
    pub fn terrain_tunnel_remove(&mut self, tunnel: Entity) -> bool {
        self.has_tunnels() && host_call!(self, terrain_tunnel_remove, tunnel.0)
    }

    /// How much of the terrain the camera sees through, 0 (none) to 1 (all of it): a view of
    /// tunnels and pipes. Trees and grass are hidden from one half on. False for a value that is
    /// not finite.
    pub fn terrain_set_xray(&mut self, amount: f32) -> bool {
        self.has_tunnels() && host_call!(self, terrain_set_xray, amount)
    }
}
