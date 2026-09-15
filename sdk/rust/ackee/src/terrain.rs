//! ABI 1.8: terrain queries.

use glam::Vec3;

use crate::Context;

/// The splat layer painted most under a point: its index in the terrain's manifest and its
/// name (for choosing footstep sounds, say).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainLayer {
    pub index: u32,
    pub name: String,
}

impl Context<'_> {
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
