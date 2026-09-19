//! Animation compression: fewer keys, and keys that fit in sixteen bits.
//!
//! A clip exported from a DCC tool is baked: a key on every joint on every frame, most of
//! them saying nothing the keys either side of them do not. [`compress_clip`] fits each
//! linear channel with as few keys as stay within a tolerance of the original, then snaps
//! what is left onto the grids the cooked format stores in 16 bits (rotations as four
//! signed fractions, translations and scales as fractions of the channel's largest
//! component). As with meshes, the precision is given up here, in one explicit step, and
//! the cooked encoder stays lossless: it writes a channel short only when every value
//! already sits on its grid.
//!
//! Step and cubic-spline channels are left alone: a step channel's keys are all meaningful
//! and a spline's tangents are its author's intent. Morph weight channels lose redundant
//! keys and keep their floats.

use glam::{Quat, Vec3};

use crate::animation::{AnimationClip, Channel, Keyframes, MorphChannel};

/// How much a compressed clip may differ from its source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationTolerance {
    /// Metres.
    pub translation: f32,
    /// Radians.
    pub rotation: f32,
    pub scale: f32,
    /// Morph weight.
    pub weight: f32,
}

impl Default for AnimationTolerance {
    /// Half a millimetre, a twentieth of a degree: below what a player can see on a
    /// character a metre from the camera.
    fn default() -> Self {
        Self {
            translation: 0.0005,
            rotation: 0.05f32.to_radians(),
            scale: 0.0005,
            weight: 0.002,
        }
    }
}

/// Compresses every clip of a model in place.
pub fn compress_animations(clips: &mut [AnimationClip], tolerance: &AnimationTolerance) {
    clips
        .iter_mut()
        .for_each(|clip| compress_clip(clip, tolerance));
}

/// Compresses one clip in place.
pub fn compress_clip(clip: &mut AnimationClip, tolerance: &AnimationTolerance) {
    for channel in &mut clip.channels {
        if channel.step {
            continue;
        }
        match &mut channel.values {
            Keyframes::Translation(values) => {
                reduce(&mut channel.times, values, |a, b, t, v| {
                    a.lerp(b, t).distance(v) <= tolerance.translation
                });
                snap_scaled(values);
            }
            Keyframes::Scale(values) => {
                reduce(&mut channel.times, values, |a, b, t, v| {
                    a.lerp(b, t).distance(v) <= tolerance.scale
                });
                snap_scaled(values);
            }
            Keyframes::Rotation(values) => {
                reduce(&mut channel.times, values, |a, b, t, v| {
                    // Twice the vector part of the difference is the angle, without the
                    // noise `acos` has this close to zero.
                    let apart = a.slerp(b, t) * v.inverse();
                    apart.xyz().length() * 2.0 <= tolerance.rotation
                });
                for q in values.iter_mut() {
                    *q = Quat::from_array(q.to_array().map(|c| from_snorm16(to_snorm16(c))));
                }
            }
            Keyframes::CubicTranslation(_)
            | Keyframes::CubicRotation(_)
            | Keyframes::CubicScale(_) => {}
        }
    }
    for channel in &mut clip.morph_channels {
        if !channel.step && channel.tangents.is_empty() {
            reduce(&mut channel.times, &mut channel.values, |a, b, t, v| {
                (a + (b - a) * t - v).abs() <= tolerance.weight
            });
        }
    }
}

/// Keeps the fewest keys whose straight lines stay `within` tolerance of every key dropped:
/// from each kept key, the span is stretched as far as it will go.
fn reduce<T: Copy>(
    times: &mut Vec<f32>,
    values: &mut Vec<T>,
    within: impl Fn(T, T, f32, T) -> bool,
) {
    let count = times.len().min(values.len());
    if count < 3 {
        return;
    }
    let mut keep = vec![0usize];
    let mut start = 0;
    while start < count - 1 {
        let mut end = start + 1;
        // The furthest key such that every key between is reproduced by the line to it.
        for candidate in start + 2..count {
            let span = times[candidate] - times[start];
            let fits = (start + 1..candidate).all(|middle| {
                let t = if span > 0.0 {
                    (times[middle] - times[start]) / span
                } else {
                    0.0
                };
                within(values[start], values[candidate], t, values[middle])
            });
            if !fits {
                break;
            }
            end = candidate;
        }
        keep.push(end);
        start = end;
    }
    *times = keep.iter().map(|&i| times[i]).collect();
    *values = keep.iter().map(|&i| values[i]).collect();
}

pub(crate) fn to_snorm16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

pub(crate) fn from_snorm16(q: i16) -> f32 {
    f32::from(q) / 32767.0
}

/// The largest component of a list of vectors: what its 16-bit values are fractions of.
pub(crate) fn vector_scale(values: &[Vec3]) -> f32 {
    values
        .iter()
        .flat_map(|v| v.to_array())
        .fold(0.0f32, |m, c| m.max(c.abs()))
}

pub(crate) fn to_scaled16(v: f32, scale: f32) -> i16 {
    if scale > 0.0 {
        to_snorm16(v / scale)
    } else {
        0
    }
}

pub(crate) fn from_scaled16(q: i16, scale: f32) -> f32 {
    from_snorm16(q) * scale
}

fn snap_scaled(values: &mut [Vec3]) {
    let scale = vector_scale(values);
    for v in values.iter_mut() {
        *v = Vec3::from_array(
            v.to_array()
                .map(|c| from_scaled16(to_scaled16(c, scale), scale)),
        );
    }
}

/// The 16-bit form of a linear channel's values, if every one sits on its grid: the scale
/// (1 for rotations) and the components of each key.
pub(crate) fn quantized_keys(channel: &Channel) -> Option<(f32, Vec<i16>)> {
    let exact =
        |value: f32, q: i16, scale: f32| from_scaled16(q, scale).to_bits() == value.to_bits();
    match &channel.values {
        Keyframes::Translation(values) | Keyframes::Scale(values) => {
            let scale = vector_scale(values);
            let mut out = Vec::with_capacity(values.len() * 3);
            for c in values.iter().flat_map(|v| v.to_array()) {
                let q = to_scaled16(c, scale);
                if !exact(c, q, scale) {
                    return None;
                }
                out.push(q);
            }
            Some((scale, out))
        }
        Keyframes::Rotation(values) => {
            let mut out = Vec::with_capacity(values.len() * 4);
            for c in values.iter().flat_map(|q| q.to_array()) {
                let q = to_snorm16(c);
                if from_snorm16(q).to_bits() != c.to_bits() {
                    return None;
                }
                out.push(q);
            }
            Some((1.0, out))
        }
        _ => None,
    }
}

/// How many keys a clip holds, joints and morphs together.
pub fn key_count(clip: &AnimationClip) -> usize {
    let joints: usize = clip.channels.iter().map(|c| c.times.len()).sum();
    let morphs: usize = clip
        .morph_channels
        .iter()
        .map(|c: &MorphChannel| c.times.len())
        .sum();
    joints + morphs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::JointPose;

    /// A baked clip: a key every sixtieth of a second on a smooth swing, a straight slide
    /// and a joint that never moves.
    fn baked() -> AnimationClip {
        let times: Vec<f32> = (0..=120).map(|i| i as f32 / 60.0).collect();
        AnimationClip {
            name: "Baked".into(),
            duration: 2.0,
            channels: vec![
                Channel {
                    joint: 0,
                    times: times.clone(),
                    values: Keyframes::Rotation(
                        times
                            .iter()
                            .map(|t| Quat::from_rotation_x((t * 3.0).sin() * 0.8))
                            .collect(),
                    ),
                    step: false,
                },
                Channel {
                    joint: 0,
                    times: times.clone(),
                    values: Keyframes::Translation(
                        times
                            .iter()
                            .map(|t| Vec3::new(0.0, 0.95, -1.4 * t))
                            .collect(),
                    ),
                    step: false,
                },
                Channel {
                    joint: 1,
                    times: times.clone(),
                    values: Keyframes::Rotation(vec![Quat::from_rotation_y(0.3); times.len()]),
                    step: false,
                },
            ],
            morph_channels: vec![MorphChannel {
                target: 0,
                times: times.clone(),
                values: times.iter().map(|t| (t * 0.5).min(0.6)).collect(),
                tangents: Vec::new(),
                step: false,
            }],
        }
    }

    #[test]
    fn a_baked_clip_loses_most_of_its_keys_and_stays_within_tolerance() {
        let source = baked();
        let mut clip = source.clone();
        let tolerance = AnimationTolerance::default();
        compress_clip(&mut clip, &tolerance);
        assert!(
            key_count(&clip) * 5 < key_count(&source),
            "{} of {} keys left",
            key_count(&clip),
            key_count(&source)
        );
        assert_eq!(
            clip.channels[1].times.len(),
            2,
            "a straight line is two keys"
        );
        assert_eq!(clip.channels[2].times.len(), 2, "a constant is two keys");
        assert_eq!(clip.morph_channels[0].times.len(), 3, "a ramp and a hold");

        let mut worst_angle = 0.0f32;
        let mut worst_distance = 0.0f32;
        for step in 0..=480 {
            let time = step as f32 / 240.0;
            let (mut a, mut b) = (vec![JointPose::default(); 2], vec![JointPose::default(); 2]);
            source.sample(time, &mut a);
            clip.sample(time, &mut b);
            for (x, y) in a.iter().zip(&b) {
                worst_angle =
                    worst_angle.max((x.rotation * y.rotation.inverse()).xyz().length() * 2.0);
                worst_distance = worst_distance.max(x.translation.distance(y.translation));
            }
        }
        // The tolerance, plus the grid: a 16-bit fraction of a unit quaternion and of 2.8 m.
        assert!(worst_angle < tolerance.rotation + 0.0002, "{worst_angle}");
        assert!(
            worst_distance < tolerance.translation + 0.0002,
            "{worst_distance}"
        );

        for channel in &clip.channels {
            assert!(
                quantized_keys(channel).is_some(),
                "every channel is on its grid"
            );
        }
        assert!(
            quantized_keys(&source.channels[0]).is_none(),
            "the source is not"
        );
        // A second pass may find a few more keys to drop (it fits the fitted curve), but it
        // never adds any and never leaves the grid; cooking always starts from the source.
        let mut again = clip.clone();
        compress_clip(&mut again, &tolerance);
        assert!(key_count(&again) <= key_count(&clip));
        assert!(again.channels.iter().all(|c| quantized_keys(c).is_some()));
    }

    #[test]
    fn step_and_spline_channels_are_left_alone() {
        let mut clip = baked();
        clip.channels[0].step = true;
        clip.channels[1].values = Keyframes::CubicTranslation(vec![[Vec3::ZERO; 3]; 121]);
        let before = clip.clone();
        compress_clip(&mut clip, &AnimationTolerance::default());
        assert_eq!(clip.channels[0], before.channels[0]);
        assert_eq!(clip.channels[1], before.channels[1]);
    }
}
