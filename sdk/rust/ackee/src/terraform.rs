//! Runtime terraforming (ABI 1.55, ADR 0155): gameplay changes a terrain's ground while the
//! game runs, for the bed of a road the player draws, a plot levelled under a building, a
//! landscaping tool, a canal.
//!
//! - [`Context::terrain_sculpt`] works a circle of ground: raise, lower, smooth, flatten to a
//!   height or roughen with noise ([`Sculpt`]).
//! - [`Context::terrain_flatten_path`] levels the ground along a path to the path's own
//!   heights, easing back to the ground that was there either side: cut into a hill, fill
//!   across a dip.
//! - [`Context::terrain_paint`] paints one of the terrain's splat layers by name.
//!
//! Each can clear painted trees and grass from the ground it changes ([`TerrainClear`]). An
//! edit changes every terrain whose ground it reaches, at once for
//! [`Context::terrain_height_at`] and the other queries, and for drawing, colliders and grass at
//! the end of the frame.
//!
//! Changes last while the game runs but are written neither to the terrain's files nor to a
//! save slot: a game that saves keeps what it did (its roads, its plots) and does it again
//! after loading, which gives the same ground. On an older host every call answers `false`
//! and does nothing.

use ackee_script_api::*;

use crate::{Context, Vec3};

/// What a [`Sculpt`] does to the ground in its circle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SculptTool {
    /// Lifts it by `amount` metres at the centre.
    Raise,
    /// Sinks it by `amount` metres at the centre.
    Lower,
    /// Blends it toward its neighbours by `amount` (0 to 1).
    Smooth,
    /// Blends it toward `target_height` by `amount` (0 to 1; 1 sets it).
    Flatten,
    /// Adds value noise of up to `amount` metres, `noise_size` metres across.
    Noise,
}

/// What an edit clears from the ground it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerrainClear(pub u32);

impl TerrainClear {
    /// Nothing.
    pub const NONE: Self = Self(0);
    /// Painted trees standing there.
    pub const TREES: Self = Self(ACKEE_TERRAIN_CLEAR_TREES);
    /// Grass growing there.
    pub const GRASS: Self = Self(ACKEE_TERRAIN_CLEAR_GRASS);
    /// Trees and grass.
    pub const ALL: Self = Self(ACKEE_TERRAIN_CLEAR_TREES | ACKEE_TERRAIN_CLEAR_GRASS);
}

impl std::ops::BitOr for TerrainClear {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A circular sculpt ([`Context::terrain_sculpt`]). Start from one of the constructors and set
/// what else you need:
///
/// ```ignore
/// ctx.terrain_sculpt(&Sculpt { hardness: 0.8, ..Sculpt::flatten(plot, 12.0, 41.5) });
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sculpt {
    pub tool: SculptTool,
    /// The circle's centre in the world; its `y` is not read.
    pub center: Vec3,
    /// Metres to the circle's edge.
    pub radius: f32,
    /// The part of the radius (0 to 1) at full strength; beyond it the effect eases out.
    pub hardness: f32,
    /// Metres for raise, lower and noise; 0 to 1 for smooth and flatten.
    pub amount: f32,
    /// [`SculptTool::Flatten`]'s height, in the world.
    pub target_height: f32,
    /// [`SculptTool::Noise`]'s feature size in metres.
    pub noise_size: f32,
    pub seed: u32,
    pub clear: TerrainClear,
}

impl Sculpt {
    fn new(tool: SculptTool, center: Vec3, radius: f32, amount: f32) -> Self {
        Self {
            tool,
            center,
            radius,
            hardness: 0.5,
            amount,
            target_height: 0.0,
            noise_size: 8.0,
            seed: 0,
            clear: TerrainClear::NONE,
        }
    }

    /// Lifts the ground `metres` at `center`, easing out to `radius`.
    pub fn raise(center: Vec3, radius: f32, metres: f32) -> Self {
        Self::new(SculptTool::Raise, center, radius, metres)
    }

    /// Sinks the ground `metres` at `center`, easing out to `radius`.
    pub fn lower(center: Vec3, radius: f32, metres: f32) -> Self {
        Self::new(SculptTool::Lower, center, radius, metres)
    }

    /// Smooths the ground by `amount` (0 to 1) in the circle.
    pub fn smooth(center: Vec3, radius: f32, amount: f32) -> Self {
        Self::new(SculptTool::Smooth, center, radius, amount)
    }

    /// Sets the ground to `height` (in the world) in the circle, easing back to the ground
    /// that was there toward its edge.
    pub fn flatten(center: Vec3, radius: f32, height: f32) -> Self {
        Self {
            target_height: height,
            ..Self::new(SculptTool::Flatten, center, radius, 1.0)
        }
    }

    /// Roughens the ground with noise of up to `metres`, `size` metres across.
    pub fn noise(center: Vec3, radius: f32, metres: f32, size: f32) -> Self {
        Self {
            noise_size: size,
            ..Self::new(SculptTool::Noise, center, radius, metres)
        }
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.55 terraforming calls.
    pub fn has_terraforming(&self) -> bool {
        self.api().abi_minor >= ACKEE_TERRAFORM_MINOR
    }

    /// Sculpts the ground in a circle. True when ground changed; false for a value that is not
    /// finite, a radius that is not positive, a circle off every terrain, in a parallel tick,
    /// and on an older host.
    pub fn terrain_sculpt(&mut self, sculpt: &Sculpt) -> bool {
        if !self.has_terraforming() {
            return false;
        }
        let desc = AckeeTerrainSculpt {
            struct_size: size_of::<AckeeTerrainSculpt>() as u32,
            tool: match sculpt.tool {
                SculptTool::Raise => ACKEE_SCULPT_RAISE,
                SculptTool::Lower => ACKEE_SCULPT_LOWER,
                SculptTool::Smooth => ACKEE_SCULPT_SMOOTH,
                SculptTool::Flatten => ACKEE_SCULPT_FLATTEN,
                SculptTool::Noise => ACKEE_SCULPT_NOISE,
            },
            flags: sculpt.clear.0,
            center: AckeeVec3 {
                x: sculpt.center.x,
                y: sculpt.center.y,
                z: sculpt.center.z,
            },
            radius: sculpt.radius,
            hardness: sculpt.hardness,
            amount: sculpt.amount,
            target_height: sculpt.target_height,
            noise_size: sculpt.noise_size,
            seed: sculpt.seed,
        };
        host_call!(self, terrain_sculpt, &desc)
    }

    /// Levels the ground along `points` (world positions; each one's `y` is the height the
    /// ground takes there, linear between points): across `width` metres it takes the path's
    /// height, and over `falloff` metres either side it eases back to the ground that was
    /// there. One point levels a disc. `clear` clears across the width and the inner half of
    /// the falloff. True when ground changed; false for no points, more than 4,096, a value
    /// that is not finite or negative, a path off every terrain, in a parallel tick, and on an
    /// older host.
    pub fn terrain_flatten_path(
        &mut self,
        points: &[Vec3],
        width: f32,
        falloff: f32,
        clear: TerrainClear,
    ) -> bool {
        if !self.has_terraforming() || points.is_empty() {
            return false;
        }
        let Ok(count) = u32::try_from(points.len()) else {
            return false;
        };
        let raw: Vec<AckeeVec3> = points
            .iter()
            .map(|p| AckeeVec3 {
                x: p.x,
                y: p.y,
                z: p.z,
            })
            .collect();
        host_call!(
            self,
            terrain_flatten_path,
            raw.as_ptr(),
            count,
            width,
            falloff,
            clear.0
        )
    }

    /// Paints splat layer `layer` (its name in the terrain's manifest) in a circle at `center`:
    /// `amount` (0 to 1) of it at the centre, full within `hardness` (0 to 1) of `radius`,
    /// easing out to the edge. True when ground changed; false for a layer no terrain there
    /// has, a value that is not finite, a circle off every terrain, in a parallel tick, and on
    /// an older host.
    pub fn terrain_paint(
        &mut self,
        layer: &str,
        center: Vec3,
        radius: f32,
        hardness: f32,
        amount: f32,
    ) -> bool {
        if !self.has_terraforming() {
            return false;
        }
        let center = AckeeVec3 {
            x: center.x,
            y: center.y,
            z: center.z,
        };
        host_call!(
            self,
            terrain_paint,
            layer.as_ptr().cast(),
            layer.len(),
            center,
            radius,
            hardness,
            amount
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_constructors_set_their_tool_and_amount() {
        let at = Vec3::new(1.0, 2.0, 3.0);
        let flat = Sculpt::flatten(at, 10.0, 42.0);
        assert_eq!(flat.tool, SculptTool::Flatten);
        assert_eq!(flat.target_height, 42.0);
        assert_eq!(flat.amount, 1.0);
        let noise = Sculpt::noise(at, 10.0, 0.5, 4.0);
        assert_eq!((noise.amount, noise.noise_size), (0.5, 4.0));
        assert_eq!(TerrainClear::TREES | TerrainClear::GRASS, TerrainClear::ALL);
    }
}
