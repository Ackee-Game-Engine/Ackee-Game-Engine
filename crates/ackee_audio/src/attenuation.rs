//! Attenuation beyond the two laws (Phase 83c): curves a project draws, shapes a sound comes
//! from, and the air's absorption of high frequencies.
//!
//! - **Curves.** `[[audio.attenuation]]` in `ackee.toml` names a curve of `(distance, gain)`
//!   points, the distance a fraction of the way from a sound's minimum distance (0) to its
//!   maximum (1), the gain linear, straight lines between them. [`register_curve`] puts it in
//!   a process-wide table, as project buses are, and a sound uses it as
//!   [`Rolloff::Curve`](crate::spatial::Rolloff::Curve) by its number.
//! - **Shapes.** A sound can come from more than a point: a sphere, a box or a capsule (a
//!   river, a machine room, a corridor of wind) is heard at full volume inside it and from its
//!   nearest surface outside it, so distance is measured to the shape; a cone makes a source
//!   directional (a loudspeaker, a voice), full volume inside its inner angle and falling to
//!   its outer gain at its outer angle. [`SourceShape::distance`] and [`SourceShape::cone_gain`].
//! - **Air absorption.** The air takes high frequencies away with distance, about as the square
//!   of the frequency (ISO 9613-1 at 20 °C and 50% humidity loses some 0.1 dB a metre at
//!   8 kHz). [`AirAbsorption::low_pass`] is the frequency a sound has lost 3 dB at after a
//!   distance, which the voice's low-pass is set to: 13.9 kHz at 10 m, 4.4 kHz at 100 m,
//!   1.4 kHz at a kilometre, scaled by the project's `air_absorption`.
//!
//! All of it is plain arithmetic on the game thread's numbers, so the record and the device
//! agree, and none of it changes a sound that does not ask for it.

use std::sync::RwLock;

use ackee_core::math::{Quat, Vec3};

/// The most curves a process can name.
pub const MAX_CURVES: usize = 240;

/// A curve's points: `(fraction of the way from minimum to maximum distance, gain)`.
#[derive(Debug, Clone, PartialEq)]
pub struct AttenuationCurve {
    pub name: String,
    pub points: Vec<(f32, f32)>,
}

impl AttenuationCurve {
    /// The gain at a fraction of the way (0 at the minimum distance, 1 at the maximum), the
    /// points joined by straight lines and held past either end.
    pub fn gain(&self, t: f32) -> f32 {
        let Some(first) = self.points.first() else {
            return 1.0 - t.clamp(0.0, 1.0);
        };
        if t <= first.0 {
            return first.1.max(0.0);
        }
        for pair in self.points.windows(2) {
            let ((t0, g0), (t1, g1)) = (pair[0], pair[1]);
            if t <= t1 {
                let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
                return (g0 + (g1 - g0) * f).max(0.0);
            }
        }
        self.points.last().map_or(0.0, |p| p.1.max(0.0))
    }
}

static CURVES: RwLock<Vec<AttenuationCurve>> = RwLock::new(Vec::new());

/// Names a curve for the rest of the process (or replaces the points of one already named) and
/// gives back its number. Points are sorted by distance and clamped to 0..1; a curve with no
/// points falls in a straight line.
pub fn register_curve(name: &str, points: &[(f32, f32)]) -> Result<u8, String> {
    if name.is_empty() {
        return Err("an attenuation curve needs a name".into());
    }
    let mut points: Vec<(f32, f32)> = points
        .iter()
        .filter(|(t, g)| t.is_finite() && g.is_finite())
        .map(|&(t, g)| (t.clamp(0.0, 1.0), g.max(0.0)))
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut curves = CURVES.write().unwrap_or_else(|e| e.into_inner());
    if let Some(index) = curves.iter().position(|c| c.name == name) {
        curves[index].points = points;
        return Ok(index as u8);
    }
    if curves.len() >= MAX_CURVES {
        return Err(format!("more than {MAX_CURVES} attenuation curves"));
    }
    curves.push(AttenuationCurve {
        name: name.to_owned(),
        points,
    });
    Ok((curves.len() - 1) as u8)
}

/// A named curve's number.
pub fn curve_named(name: &str) -> Option<u8> {
    CURVES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .position(|c| c.name == name)
        .map(|i| i as u8)
}

/// A curve's name, for report lines.
pub fn curve_name(index: u8) -> Option<String> {
    CURVES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(index as usize)
        .map(|c| c.name.clone())
}

/// The gain curve `index` gives a fraction of the way; a straight line for a curve not named.
pub fn curve_gain(index: u8, t: f32) -> f32 {
    let curves = CURVES.read().unwrap_or_else(|e| e.into_inner());
    match curves.get(index as usize) {
        Some(curve) => curve.gain(t),
        None => 1.0 - t.clamp(0.0, 1.0),
    }
}

/// What a sound comes from (Phase 83c).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SourceShape {
    /// A point: distance is to the sound's position.
    #[default]
    Point,
    /// A ball of `radius` metres round the position.
    Sphere { radius: f32 },
    /// A box of half extents turned by a rotation, centred on the position.
    Box { half_extents: Vec3, rotation: Quat },
    /// A capsule: a segment `half_height` either way along the rotation's Y, `radius` round it.
    Capsule {
        radius: f32,
        half_height: f32,
        rotation: Quat,
    },
    /// A point that faces `forward`: full volume within `inner` degrees of it (the full cone's
    /// angle), `outer_gain` (linear) beyond `outer` degrees, eased between.
    Cone {
        forward: Vec3,
        inner: f32,
        outer: f32,
        outer_gain: f32,
    },
}

impl SourceShape {
    /// The name a report line gives it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Point => "point",
            Self::Sphere { .. } => "sphere",
            Self::Box { .. } => "box",
            Self::Capsule { .. } => "capsule",
            Self::Cone { .. } => "cone",
        }
    }

    /// How far `listener` is from the shape placed at `position`: 0 inside it.
    pub fn distance(&self, position: Vec3, listener: Vec3) -> f32 {
        let offset = listener - position;
        match *self {
            Self::Point | Self::Cone { .. } => offset.length(),
            Self::Sphere { radius } => (offset.length() - radius.max(0.0)).max(0.0),
            Self::Box {
                half_extents,
                rotation,
            } => {
                let local = rotation.inverse() * offset;
                let outside = (local.abs() - half_extents.abs()).max(Vec3::ZERO);
                outside.length()
            }
            Self::Capsule {
                radius,
                half_height,
                rotation,
            } => {
                let local = rotation.inverse() * offset;
                let y = local.y.clamp(-half_height.abs(), half_height.abs());
                ((local - Vec3::new(0.0, y, 0.0)).length() - radius.max(0.0)).max(0.0)
            }
        }
    }

    /// The nearest point of the shape to `listener`: where the sound is heard from (for its
    /// pan), the listener's own place when inside.
    pub fn nearest(&self, position: Vec3, listener: Vec3) -> Vec3 {
        let offset = listener - position;
        match *self {
            Self::Point | Self::Cone { .. } => position,
            Self::Sphere { radius } => {
                let d = offset.length();
                if d <= radius {
                    listener
                } else {
                    position + offset / d * radius
                }
            }
            Self::Box {
                half_extents,
                rotation,
            } => {
                let local = rotation.inverse() * offset;
                let half = half_extents.abs();
                position + rotation * local.clamp(-half, half)
            }
            Self::Capsule {
                radius,
                half_height,
                rotation,
            } => {
                let local = rotation.inverse() * offset;
                let y = local.y.clamp(-half_height.abs(), half_height.abs());
                let axis = Vec3::new(0.0, y, 0.0);
                let away = local - axis;
                let d = away.length();
                let local = if d <= radius {
                    local
                } else {
                    axis + away / d * radius
                };
                position + rotation * local
            }
        }
    }

    /// A cone's gain towards `listener`: 1 for any other shape.
    pub fn cone_gain(&self, position: Vec3, listener: Vec3) -> f32 {
        let Self::Cone {
            forward,
            inner,
            outer,
            outer_gain,
        } = *self
        else {
            return 1.0;
        };
        let to = listener - position;
        let (Some(to), Some(forward)) = (to.try_normalize(), forward.try_normalize()) else {
            return 1.0;
        };
        let angle = libm::acosf(to.dot(forward).clamp(-1.0, 1.0)).to_degrees() * 2.0;
        let (inner, outer) = (inner.max(0.0), outer.max(inner.max(0.0)));
        if angle <= inner {
            1.0
        } else if angle >= outer {
            outer_gain.clamp(0.0, 1.0)
        } else {
            let t = (angle - inner) / (outer - inner).max(1e-6);
            1.0 + (outer_gain.clamp(0.0, 1.0) - 1.0) * t
        }
    }
}

/// The air's absorption: off at 0, physical at 1.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct AirAbsorption {
    pub scale: f32,
}

impl AirAbsorption {
    /// Absorption's constant: decibels a metre per hertz squared (0.1 dB/m at 8 kHz).
    const K: f64 = 0.1 / (8_000.0 * 8_000.0);

    /// The low-pass a sound `distance` metres away is given: where it has lost 3 dB, capped at
    /// 20 kHz (none) and never under 200 Hz.
    pub fn low_pass(&self, distance: f32) -> f32 {
        if self.scale <= 0.0 || distance.is_nan() || distance <= 0.0 || !distance.is_finite() {
            return crate::dsp::FilterSettings::OFF.low_pass;
        }
        let f = libm::sqrt(3.0 / (Self::K * f64::from(self.scale) * f64::from(distance)));
        (f as f32).clamp(200.0, crate::dsp::FilterSettings::OFF.low_pass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_curve_is_followed_between_its_points() {
        let index = register_curve("test_knee", &[(0.5, 0.2), (0.0, 1.0), (1.0, 0.0)]).unwrap();
        assert_eq!(curve_named("test_knee"), Some(index));
        assert_eq!(curve_gain(index, 0.0), 1.0);
        assert!((curve_gain(index, 0.25) - 0.6).abs() < 1e-6);
        assert!((curve_gain(index, 0.75) - 0.1).abs() < 1e-6);
        assert_eq!(curve_gain(index, 2.0), 0.0);
        // Named again, replaced in place.
        assert_eq!(register_curve("test_knee", &[(0.0, 0.5)]).unwrap(), index);
        assert_eq!(curve_gain(index, 0.9), 0.5);
    }

    #[test]
    fn inside_a_shape_is_no_distance_and_outside_is_to_its_surface() {
        let p = Vec3::new(10.0, 0.0, 0.0);
        let sphere = SourceShape::Sphere { radius: 3.0 };
        assert_eq!(sphere.distance(p, Vec3::new(11.0, 0.0, 0.0)), 0.0);
        assert!((sphere.distance(p, Vec3::new(20.0, 0.0, 0.0)) - 7.0).abs() < 1e-5);
        let boxed = SourceShape::Box {
            half_extents: Vec3::new(5.0, 1.0, 1.0),
            rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        };
        // Turned a quarter, its long side lies along Z.
        assert_eq!(boxed.distance(p, Vec3::new(10.0, 0.0, 4.0)), 0.0);
        assert!((boxed.distance(p, Vec3::new(13.0, 0.0, 0.0)) - 2.0).abs() < 1e-4);
        let capsule = SourceShape::Capsule {
            radius: 1.0,
            half_height: 4.0,
            rotation: Quat::IDENTITY,
        };
        assert!((capsule.distance(p, Vec3::new(10.0, 3.0, 3.0)) - 2.0).abs() < 1e-5);
        assert!((capsule.distance(p, Vec3::new(10.0, 7.0, 0.0)) - 2.0).abs() < 1e-5);
        let near = sphere.nearest(p, Vec3::new(20.0, 0.0, 0.0));
        assert!((near - Vec3::new(13.0, 0.0, 0.0)).length() < 1e-5);
    }

    #[test]
    fn a_cone_is_quieter_behind() {
        let cone = SourceShape::Cone {
            forward: Vec3::NEG_Z,
            inner: 60.0,
            outer: 300.0,
            outer_gain: 0.25,
        };
        let p = Vec3::ZERO;
        assert_eq!(cone.cone_gain(p, Vec3::new(0.0, 0.0, -5.0)), 1.0);
        assert_eq!(cone.cone_gain(p, Vec3::new(0.0, 0.0, 5.0)), 0.25);
        let side = cone.cone_gain(p, Vec3::new(5.0, 0.0, 0.0));
        assert!(side < 1.0 && side > 0.25, "{side}");
        assert_eq!(SourceShape::Point.cone_gain(p, Vec3::X), 1.0);
    }

    #[test]
    fn the_air_darkens_far_sounds() {
        let air = AirAbsorption { scale: 1.0 };
        assert!(
            (air.low_pass(100.0) - 4_382.0).abs() < 5.0,
            "{}",
            air.low_pass(100.0)
        );
        assert!(air.low_pass(1_000.0) < air.low_pass(100.0));
        assert_eq!(AirAbsorption::default().low_pass(1_000.0), 20_000.0);
        assert_eq!(air.low_pass(0.5), 20_000.0);
    }
}
