//! Procedural terrain (ABI 1.34, Phase 51): the biome under a point, and the points a
//! terrain's runtime scatter layers place.
//!
//! A runtime scatter layer is grown where the game asks rather than stored in the tiles: the
//! same points for a seed every run, wherever the player stands, on whatever ground is
//! streamed in. Gameplay can place its own things there (bushes to forage, rocks to mine).
//!
//! On an engine older than 1.34 every call answers `None` or nothing.

use ackee_script_api::*;

use crate::{Context, Vec3};

/// A biome: its index in the terrain's biome map, and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Biome {
    pub index: u32,
    pub name: String,
}

/// A point a scatter layer placed: on the ground, turned and scaled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScatterPoint {
    pub position: Vec3,
    /// Radians around +Y.
    pub yaw: f32,
    pub scale: f32,
}

impl Context<'_> {
    /// Whether the host has the ABI 1.34 calls.
    pub fn has_terrain_gen(&self) -> bool {
        self.api().abi_minor >= ACKEE_TERRAIN_GEN_MINOR
    }

    /// The biome under a world point (its Y is ignored); `None` where no terrain with a biome
    /// map is under it.
    pub fn terrain_biome_at(&self, at: Vec3) -> Option<Biome> {
        if !self.has_terrain_gen() {
            return None;
        }
        let mut name = [0u8; 64];
        let mut length = 0usize;
        // SAFETY: `name` has room for 64 bytes and `length` is writable.
        let index = unsafe {
            (self.api().terrain_biome_at)(
                self.raw.host,
                at.x,
                at.z,
                name.as_mut_ptr().cast(),
                name.len(),
                &mut length,
            )
        };
        let mut text = name[..length.min(name.len())].to_vec();
        if length > name.len() {
            text = vec![0; length];
            // SAFETY: as above, with room for the whole name.
            unsafe {
                (self.api().terrain_biome_at)(
                    self.raw.host,
                    at.x,
                    at.z,
                    text.as_mut_ptr().cast(),
                    text.len(),
                    &mut length,
                )
            };
        }
        (index >= 0).then(|| Biome {
            index: index as u32,
            name: String::from_utf8_lossy(&text).into_owned(),
        })
    }

    /// The points the runtime scatter layer `layer` places within `radius` metres of `at`
    /// (across the ground), nearest first.
    pub fn terrain_scatter_near(&self, layer: &str, at: Vec3, radius: f32) -> Vec<ScatterPoint> {
        if !self.has_terrain_gen() {
            return Vec::new();
        }
        let center = AckeeVec3 {
            x: at.x,
            y: at.y,
            z: at.z,
        };
        let ask = |out: *mut AckeeScatterPoint, capacity: u32| {
            // SAFETY: `layer` is valid for the call and `out` has room for `capacity` points.
            unsafe {
                (self.api().terrain_scatter_near)(
                    self.raw.host,
                    layer.as_ptr().cast(),
                    layer.len(),
                    center,
                    radius,
                    out,
                    capacity,
                )
            }
        };
        let count = ask(std::ptr::null_mut(), 0);
        let mut points = vec![AckeeScatterPoint::default(); count as usize];
        let written = ask(points.as_mut_ptr(), count).min(count);
        points.truncate(written as usize);
        points
            .into_iter()
            .map(|p| ScatterPoint {
                position: Vec3::new(p.position.x, p.position.y, p.position.z),
                yaw: p.yaw,
                scale: p.scale,
            })
            .collect()
    }
}
