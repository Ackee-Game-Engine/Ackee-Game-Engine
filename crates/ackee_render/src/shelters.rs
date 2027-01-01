//! Places under the ground (ABI 1.60, ADR 0160): the insides of tunnels, which the sky does not
//! light and its rain and snow do not reach.
//!
//! The ambient light a surface gets is the whole sky's, wherever the surface is. Shadow maps
//! keep the sun out of a tunnel; nothing keeps the sky out, short of probes that not every tier
//! or scene has. So the frame carries the nearest [`MAX_SHELTERS`] stretches of tunnel, each
//! with how much of the sky its ends see, and the shaders (`sky_shelter` in
//! `common/frame.wesl`) dim what falls inside one. A frame with none tests one number.

use ackee_core::math::Vec3;

/// The stretches one frame carries. `Frame::shelters` in `common/frame.wesl` holds two vectors
/// for each.
pub const MAX_SHELTERS: usize = 32;

/// A straight stretch of tunnel between two points of its floor, in the world: walls half of
/// `radius` high under a round arch, `1.5 * radius` tall.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shelter {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    /// How much of the sky is seen at `a` and at `b`, 0 to 1.
    pub sky_a: f32,
    pub sky_b: f32,
}

/// What the frame uniform carries of them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ShelterFrame {
    pub count: f32,
    pub min: [f32; 4],
    pub max: [f32; 4],
    pub packed: [[f32; 4]; MAX_SHELTERS * 2],
}

/// The stretches nearest the camera, packed.
pub(crate) fn pack(shelters: &[Shelter], camera: Vec3) -> ShelterFrame {
    let mut out = ShelterFrame {
        count: 0.0,
        min: [0.0; 4],
        max: [0.0; 4],
        packed: [[0.0; 4]; MAX_SHELTERS * 2],
    };
    if shelters.is_empty() {
        return out;
    }
    let distance = |s: &Shelter| {
        let along = s.b - s.a;
        let t = (camera - s.a).dot(along) / along.length_squared().max(1e-6);
        camera.distance_squared(s.a + along * t.clamp(0.0, 1.0))
    };
    let mut near: Vec<(f32, &Shelter)> = shelters.iter().map(|s| (distance(s), s)).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(MAX_SHELTERS);
    let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for (i, (_, s)) in near.iter().enumerate() {
        let reach = Vec3::new(1.0, 1.6, 1.0) * (s.radius + 0.35);
        min = min.min(s.a.min(s.b) - reach);
        max = max.max(s.a.max(s.b) + reach);
        let byte = |sky: f32| (sky.clamp(0.0, 1.0) * 255.0).round();
        out.packed[2 * i] = s.a.extend(s.radius).to_array();
        out.packed[2 * i + 1] = s.b.extend(byte(s.sky_a) * 256.0 + byte(s.sky_b)).to_array();
    }
    out.count = near.len() as f32;
    out.min = min.extend(0.0).to_array();
    out.max = max.extend(0.0).to_array();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_stretches_are_kept_and_boxed() {
        let stretch = |x: f32| Shelter {
            a: Vec3::new(x, 0.0, 0.0),
            b: Vec3::new(x + 10.0, 0.0, 0.0),
            radius: 4.0,
            sky_a: 1.0,
            sky_b: 0.0,
        };
        let many: Vec<Shelter> = (0..50).rev().map(|i| stretch(i as f32 * 10.0)).collect();
        let frame = pack(&many, Vec3::ZERO);
        assert_eq!(frame.count, MAX_SHELTERS as f32);
        assert_eq!(frame.packed[0], [0.0, 0.0, 0.0, 4.0]);
        assert_eq!(frame.packed[1], [10.0, 0.0, 0.0, 255.0 * 256.0]);
        assert!(frame.min[0] < -4.0 && frame.max[0] > 320.0 && frame.max[0] < 330.0);
        assert_eq!(pack(&[], Vec3::ZERO).count, 0.0);
    }
}
