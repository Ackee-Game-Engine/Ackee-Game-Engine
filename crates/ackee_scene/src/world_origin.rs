//! Where the world's origin has moved to (Phase 55c): what the engine's floating origin keeps
//! and the script host reads. The rebase itself is `ackee_engine::world_origin`.

use ackee_core::math::Vec3;

use crate::format::FloatingOriginDesc;

/// Where the world's origin has moved to, and how often.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldOrigin {
    /// The absolute position of `(0, 0, 0)`, metres.
    pub offset: [f64; 3],
    /// Rebases so far: a module that cached an absolute position knows to look again.
    pub epoch: u64,
    /// The scene's settings; `None` never moves the world.
    pub settings: Option<FloatingOriginDesc>,
}

impl WorldOrigin {
    /// A world translation as an absolute position.
    pub fn absolute(&self, local: Vec3) -> [f64; 3] {
        [
            self.offset[0] + f64::from(local.x),
            self.offset[1] + f64::from(local.y),
            self.offset[2] + f64::from(local.z),
        ]
    }

    /// An absolute position as a world translation now.
    pub fn local(&self, absolute: [f64; 3]) -> Vec3 {
        Vec3::new(
            (absolute[0] - self.offset[0]) as f32,
            (absolute[1] - self.offset[1]) as f32,
            (absolute[2] - self.offset[2]) as f32,
        )
    }

    pub fn moved(&self) -> bool {
        self.offset != [0.0; 3]
    }
}
