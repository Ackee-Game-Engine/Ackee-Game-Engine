//! ABI 1.8: terrain queries. ABI 1.57: painted trees that fall (ADR 0156).

use ackee_script_api::{ACKEE_TERRAIN_TREES_MINOR, AckeeTerrainTree, AckeeVec3};
use glam::Vec3;

use crate::context::raw_vec3;
use crate::{Context, Entity};

/// The splat layer painted most under a point: its index in the terrain's manifest and its
/// name (for choosing footstep sounds, say).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainLayer {
    pub index: u32,
    pub name: String,
}

/// A painted tree of a terrain (ABI 1.57).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainTree {
    /// The terrain entity it is painted on.
    pub terrain: Entity,
    /// Its tile, and its place in the tile's list: the same tree on every machine.
    pub tile: (u32, u32),
    pub index: u32,
    /// Which of the terrain manifest's `trees` it is.
    pub layer: u32,
    /// Where it stands, or stood, in the world.
    pub position: Vec3,
    pub scale: f32,
    /// The way it falls, a horizontal unit vector; zero for a tree that stands.
    pub direction: Vec3,
}

impl TerrainTree {
    fn from_raw(raw: &AckeeTerrainTree) -> Self {
        let vec = |v: AckeeVec3| Vec3::new(v.x, v.y, v.z);
        Self {
            terrain: Entity(raw.terrain),
            tile: (raw.tile_x, raw.tile_z),
            index: raw.index,
            layer: raw.layer,
            position: vec(raw.position),
            scale: raw.scale,
            direction: vec(raw.direction),
        }
    }
}

impl Context<'_> {
    /// Whether the engine's painted trees fall (ABI 1.57).
    pub fn has_terrain_trees(&self) -> bool {
        self.api().abi_minor >= ACKEE_TERRAIN_TREES_MINOR
    }

    /// The standing painted tree whose trunk is nearest `point`, at most `radius` metres from
    /// it. Tells a tree from the ground for a ray that hit a terrain:
    /// `ctx.terrain_tree_at(hit.point, 0.2)` is the tree it hit, or nothing for the ground.
    /// Always nothing on an engine older than 1.57.
    pub fn terrain_tree_at(&self, point: Vec3, radius: f32) -> Option<TerrainTree> {
        if !self.has_terrain_trees() {
            return None;
        }
        let point = raw_vec3(point);
        let mut out = AckeeTerrainTree::default();
        host_call!(self, terrain_tree_at, &point, radius, &mut out)
            .then(|| TerrainTree::from_raw(&out))
    }

    /// Fells the painted trees within `radius` metres of `center`: they lose their colliders
    /// and topple along `direction`, or away from the centre for [`Vec3::ZERO`]. A foliage layer
    /// with `fell` stands up to a `strength` (kg·m/s) under its `momentum`; a layer without falls
    /// to any, and [`f32::INFINITY`] fells everything. How many fell. The server's and
    /// standalone play's to call: 0 on a networked client, which sees the server's trees fall.
    pub fn terrain_fell_trees(
        &mut self,
        center: Vec3,
        radius: f32,
        direction: Vec3,
        strength: f32,
    ) -> u32 {
        if !self.has_terrain_trees() {
            return 0;
        }
        let (center, direction) = (raw_vec3(center), raw_vec3(direction));
        host_call!(
            self,
            terrain_fell_trees,
            &center,
            radius,
            &direction,
            strength
        )
    }

    /// The trees that started to fall this frame, whatever felled them, on every machine of a
    /// networked game: for the crack and the dust. Read it in `on_update`, which sees what the
    /// same frame's fixed steps felled.
    pub fn terrain_trees_felled(&self) -> Vec<TerrainTree> {
        let mut felled = Vec::new();
        if self.has_terrain_trees() {
            let mut out = AckeeTerrainTree::default();
            while host_call!(self, terrain_tree_felled, felled.len() as u32, &mut out) {
                felled.push(TerrainTree::from_raw(&out));
            }
        }
        felled
    }

    /// The world height of the terrain's ground under world (`x`, `z`): the height a ray
    /// straight down hits. Nothing off the terrain, over holes or on tiles that haven't
    /// loaded.
    pub fn terrain_height_at(&self, x: f32, z: f32) -> Option<f32> {
        let mut out = 0.0;
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().terrain_height_at)(self.raw.host, x, z, &mut out) };
        found.then_some(out)
    }

    /// The upward unit normal of the terrain's ground under world (`x`, `z`).
    pub fn terrain_normal_at(&self, x: f32, z: f32) -> Option<Vec3> {
        let mut out = ackee_script_api::AckeeVec3::default();
        // SAFETY: `out` is writable.
        let found = unsafe { (self.api().terrain_normal_at)(self.raw.host, x, z, &mut out) };
        found.then(|| Vec3::new(out.x, out.y, out.z))
    }

    /// The splat layer with the most weight under world (`x`, `z`).
    pub fn terrain_layer_at(&self, x: f32, z: f32) -> Option<TerrainLayer> {
        let mut buffer = [0u8; 64];
        let mut length = 0usize;
        // SAFETY: `buffer` is writable for its length and `length` is writable.
        let index = unsafe {
            (self.api().terrain_layer_at)(
                self.raw.host,
                x,
                z,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut length,
            )
        };
        let index = u32::try_from(index).ok()?;
        let name = if length <= buffer.len() {
            String::from_utf8_lossy(&buffer[..length]).into_owned()
        } else {
            let mut long = vec![0u8; length];
            // SAFETY: `long` is writable for `length` bytes.
            unsafe {
                (self.api().terrain_layer_at)(
                    self.raw.host,
                    x,
                    z,
                    long.as_mut_ptr().cast(),
                    length,
                    std::ptr::null_mut(),
                )
            };
            String::from_utf8_lossy(&long).into_owned()
        };
        Some(TerrainLayer { index, name })
    }
}
