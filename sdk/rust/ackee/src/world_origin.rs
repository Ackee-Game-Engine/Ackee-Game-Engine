//! A floating origin (ABI 1.38, Phase 55): where the world's origin is, in `f64`, and moving
//! it before a teleport across a large world.
//!
//! Positions everywhere else stay `f32`, relative to the origin. A scene with
//! `environment.floating_origin` moves the world back under the camera when it strays; a
//! position kept across frames as an absolute one is `origin + translation`, and
//! [`WorldOrigin::epoch`] changes whenever the origin moves.

use ackee_script_api::*;

use crate::{Context, Vec3};

/// Where the world's origin is.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WorldOrigin {
    /// Absolute metres.
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// Rebases so far.
    pub epoch: u64,
    /// Whether the scene has a floating origin (or the origin has moved).
    pub floating: bool,
}

impl WorldOrigin {
    /// A world translation as an absolute position.
    pub fn absolute(&self, local: Vec3) -> [f64; 3] {
        [
            self.x + f64::from(local.x),
            self.y + f64::from(local.y),
            self.z + f64::from(local.z),
        ]
    }

    /// An absolute position as a world translation now.
    pub fn local(&self, absolute: [f64; 3]) -> Vec3 {
        Vec3::new(
            (absolute[0] - self.x) as f32,
            (absolute[1] - self.y) as f32,
            (absolute[2] - self.z) as f32,
        )
    }
}

impl Context<'_> {
    /// Whether the host has the ABI 1.38 calls.
    pub fn has_world_origin(&self) -> bool {
        self.api().abi_minor >= ACKEE_WORLD_ORIGIN_MINOR
    }

    /// Where the world's origin is. An older host, or a world that never moved, is at zero.
    pub fn world_origin(&self) -> WorldOrigin {
        if !self.has_world_origin() {
            return WorldOrigin::default();
        }
        let mut out = AckeeWorldOrigin::default();
        // SAFETY: `out` is writable.
        let floating = unsafe { (self.api().world_origin_get)(self.raw.host, &mut out) };
        WorldOrigin {
            x: out.x,
            y: out.y,
            z: out.z,
            epoch: out.epoch,
            floating,
        }
    }

    /// Moves the world at the end of the frame so its origin is at this absolute position
    /// (rounded to whole 4 m). False on a networked client, whose world follows the server's,
    /// and on an older host.
    pub fn rebase_world_origin(&mut self, at: [f64; 3]) -> bool {
        // SAFETY: plain values.
        self.has_world_origin()
            && unsafe { (self.api().world_origin_rebase)(self.raw.host, at[0], at[1], at[2]) }
    }
}
