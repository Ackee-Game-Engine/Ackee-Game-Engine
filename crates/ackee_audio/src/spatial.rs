//! Positional sound (Phase 31a): how loud a sound at a point is in each speaker.
//!
//! A sound with a place is heard from the [`Listener`] (the engine puts it on the active camera
//! every frame). Two things change with where it is:
//!
//! - **Distance.** Full volume within [`Spatial::min_distance`], silent beyond
//!   [`Spatial::max_distance`], and between them the [`Rolloff`] law.
//! - **Direction** (Phase 40c). The pan follows the angle from straight ahead in a straight
//!   line, hard over at 90 degrees, so a sound sweeps across the speakers at an even rate as
//!   the listener turns (the old pan was that angle's sine, which crowds the sides), and the
//!   speakers keep equal power across the sweep. A sound behind is panned as its mirror in
//!   front and given a **rear cue**: up to [`REAR_DB`] quieter in both ears and low-passed at
//!   [`REAR_LOW_PASS`] Hz directly behind. A sound closer than the minimum distance is pulled
//!   towards the middle, so walking through one does not snap it from ear to ear.
//! - **Motion** (Phase 40c). The listener's and the source's velocities give a Doppler shift,
//!   `(c - v_listener) / (c - v_source)` along the line between them with `c` the speed of
//!   sound, clamped to an octave either way.
//!
//! The gains here are what the device plays: [`stereo_gains`] is kira's own panning law
//! (`Frame::panned`), so a test that reads them reads what reaches the speakers. Everything is
//! plain `f32` arithmetic with no device, so it is tested without one.

use ackee_core::math::Vec3;

use crate::attenuation::{AirAbsorption, SourceShape};

/// How a sound fades between its minimum and maximum distances.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Rolloff {
    /// The inverse-distance law, `min / distance`, which is how a real point source fades,
    /// eased so that it reaches silence at the maximum distance instead of jumping there.
    #[default]
    Inverse,
    /// Full volume at the minimum distance, falling in a straight line to silence at the
    /// maximum.
    Linear,
    /// Falling evenly in decibels (Phase 83c): from 0 dB at the minimum distance to
    /// [`LOGARITHMIC_FLOOR_DB`] at the maximum, then silence.
    Logarithmic,
    /// A curve the project drew (Phase 83c), by its number in
    /// [`crate::attenuation::register_curve`]'s table.
    Curve(u8),
}

/// Where [`Rolloff::Logarithmic`] has fallen to at the maximum distance.
pub const LOGARITHMIC_FLOOR_DB: f32 = -60.0;

impl Rolloff {
    /// The ABI's number for it (`ACKEE_ROLLOFF_*`): 0 and 1 for the two laws, 2 for the
    /// logarithmic one and 16 on for a project's curves (Phase 83c; the header names only the
    /// first two until ABI 1.51).
    pub fn index(self) -> u8 {
        match self {
            Rolloff::Inverse => 0,
            Rolloff::Linear => 1,
            Rolloff::Logarithmic => 2,
            Rolloff::Curve(curve) => 16u8.saturating_add(curve),
        }
    }

    /// The law a number names; the inverse law for one that names none.
    pub fn from_index(index: u8) -> Rolloff {
        match index {
            1 => Rolloff::Linear,
            2 => Rolloff::Logarithmic,
            16.. => Rolloff::Curve(index - 16),
            _ => Rolloff::Inverse,
        }
    }

    /// The name a report line prints: `curve` for any curve ([`Rolloff::label`] names it).
    pub fn name(self) -> &'static str {
        match self {
            Rolloff::Inverse => "inverse",
            Rolloff::Linear => "linear",
            Rolloff::Logarithmic => "logarithmic",
            Rolloff::Curve(_) => "curve",
        }
    }

    /// What a report line prints: the name, and a curve's own name after `curve:`.
    pub fn label(self) -> String {
        match self {
            Rolloff::Curve(curve) => format!(
                "curve:{}",
                crate::attenuation::curve_name(curve).unwrap_or_else(|| curve.to_string())
            ),
            other => other.name().to_owned(),
        }
    }
}

/// How a positional sound is heard.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spatial {
    /// Metres within which it is at its full volume.
    pub min_distance: f32,
    /// Metres beyond which it is silent.
    pub max_distance: f32,
    pub rolloff: Rolloff,
}

impl Default for Spatial {
    /// One metre to fifty, inverse: a footstep or a gunshot in a level.
    fn default() -> Self {
        Self {
            min_distance: 1.0,
            max_distance: 50.0,
            rolloff: Rolloff::Inverse,
        }
    }
}

impl Spatial {
    /// The smallest minimum distance: a centimetre, so that nothing divides by zero.
    pub const MIN_DISTANCE: f32 = 0.01;

    /// The settings with numbers that make sense: a minimum of at least a centimetre and a
    /// maximum of at least the minimum. A number that is not finite becomes the default's.
    pub fn clamped(self) -> Self {
        let defaults = Spatial::default();
        let min = if self.min_distance.is_finite() {
            self.min_distance.max(Self::MIN_DISTANCE)
        } else {
            defaults.min_distance
        };
        let max = if self.max_distance.is_finite() {
            self.max_distance.max(min)
        } else {
            defaults.max_distance.max(min)
        };
        Self {
            min_distance: min,
            max_distance: max,
            rolloff: self.rolloff,
        }
    }

    /// How much of its volume a sound keeps `distance` metres away: 1 within the minimum
    /// distance, 0 at the maximum and beyond.
    pub fn attenuation(&self, distance: f32) -> f32 {
        let Spatial {
            min_distance: min,
            max_distance: max,
            rolloff,
        } = self.clamped();
        if !distance.is_finite() || distance >= max {
            return if distance <= min { 1.0 } else { 0.0 };
        }
        if distance <= min {
            return 1.0;
        }
        match rolloff {
            Rolloff::Linear => 1.0 - (distance - min) / (max - min),
            Rolloff::Logarithmic => {
                let t = (distance - min) / (max - min);
                libm::powf(10.0, LOGARITHMIC_FLOOR_DB * t / 20.0)
            }
            Rolloff::Curve(curve) => {
                crate::attenuation::curve_gain(curve, (distance - min) / (max - min))
            }
            Rolloff::Inverse => {
                // min/d falls from 1 at the minimum to min/max at the maximum; taking that floor
                // off and scaling back up keeps the law's shape and lands on silence.
                let floor = min / max;
                ((min / distance - floor) / (1.0 - floor)).clamp(0.0, 1.0)
            }
        }
    }
}

/// The speed of sound in dry air at 20 °C, in metres a second, for the Doppler shift.
pub const SPEED_OF_SOUND: f32 = 343.0;
/// How much quieter a sound directly behind the listener is, in decibels.
pub const REAR_DB: f32 = -4.0;
/// The low-pass a sound directly behind the listener is given, in Hz; to the side, none.
pub const REAR_LOW_PASS: f32 = 6_000.0;
/// The Doppler shift's limit either way: an octave.
pub const MAX_DOPPLER: f32 = 2.0;

/// Where a positional sound is heard from: the active camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    /// The listener's right, a unit vector: what the pan is measured against.
    pub right: Vec3,
    /// The way the listener faces, a unit vector: what tells front from back (Phase 40c).
    pub forward: Vec3,
    /// How fast the listener is moving, in metres a second (Phase 40c).
    pub velocity: Vec3,
}

impl Default for Listener {
    /// At the origin with +X on its right, facing -Z and still, as a camera with no rotation
    /// is.
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            right: Vec3::X,
            forward: Vec3::NEG_Z,
            velocity: Vec3::ZERO,
        }
    }
}

/// What a positional sound sounds like where the listener is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialMix {
    /// The volume after distance, occlusion and the rear cue, before panning.
    pub gain: f32,
    /// -1 hard left, 0 the middle, 1 hard right.
    pub pan: f32,
    /// The left and right speakers' gains: [`stereo_gains`] of the two above.
    pub left: f32,
    pub right: f32,
    /// The Doppler shift: what the sound's playback rate is multiplied by.
    pub pitch: f32,
    /// How far behind the listener the sound is, 0 (to the side or ahead) to 1 (directly
    /// behind): how much of the rear low-pass it gets.
    pub rear: f32,
    /// The low-pass the air gives it at its distance, Hz (Phase 83c; 20 kHz for none).
    pub air_low_pass: f32,
    /// The direction it is heard from, for the HRTF (Phase 83c).
    pub direction: crate::hrtf::Direction,
}

/// How a sound reaches the listener beyond where it is (Phases 40b and 40c): the way through
/// the rooms' open portals, how much a wall is in the way, and how it moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    /// The way through the rooms: heard from `via` (the first portal), `length` metres in all.
    pub route: Option<Route>,
    /// What occlusion leaves of its volume, linear: 1 for nothing in the way.
    pub gain: f32,
    /// The source's velocity, in metres a second.
    pub velocity: Vec3,
    /// How much of the Doppler shift to give: 1 is the physical amount, 0 none.
    pub doppler: f32,
}

impl Default for Heard {
    fn default() -> Self {
        Self {
            route: None,
            gain: 1.0,
            velocity: Vec3::ZERO,
            doppler: 1.0,
        }
    }
}

/// The Doppler shift for a source at `source` moving at `source_velocity`, heard by `listener`,
/// scaled by `scale` (1 is physical), clamped to [`MAX_DOPPLER`] either way.
pub fn doppler(listener: &Listener, source: Vec3, source_velocity: Vec3, scale: f32) -> f32 {
    let offset = listener.position - source;
    let distance = offset.length();
    if !(distance > 1e-6 && distance.is_finite()) || scale <= 0.0 || !scale.is_finite() {
        return 1.0;
    }
    // Speeds along the line from the source to the listener, kept well short of sound.
    let towards = offset / distance;
    let limit = SPEED_OF_SOUND * 0.9;
    let listener_speed = (listener.velocity.dot(towards) * scale).clamp(-limit, limit);
    let source_speed = (source_velocity.dot(towards) * scale).clamp(-limit, limit);
    let ratio = (SPEED_OF_SOUND - listener_speed) / (SPEED_OF_SOUND - source_speed);
    if ratio.is_finite() {
        ratio.clamp(1.0 / MAX_DOPPLER, MAX_DOPPLER)
    } else {
        1.0
    }
}

/// A way through the rooms: [`Heard::route`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Route {
    pub via: Vec3,
    pub length: f32,
}

/// How a sound at `position` playing at `volume` is heard by `listener`.
pub fn mix(listener: &Listener, position: Vec3, volume: f32, spatial: &Spatial) -> SpatialMix {
    mix_heard(listener, position, volume, spatial, &Heard::default())
}

/// [`mix`] for a sound that reaches the listener as `heard` says: from the first portal on its
/// way and as far away as the way is long, and quieter by its occlusion.
pub fn mix_heard(
    listener: &Listener,
    position: Vec3,
    volume: f32,
    spatial: &Spatial,
    heard: &Heard,
) -> SpatialMix {
    mix_shaped(
        listener,
        position,
        volume,
        spatial,
        heard,
        &SourceShape::Point,
        &AirAbsorption::default(),
    )
}

/// [`mix_heard`] for a sound of a shape (Phase 83c), heard through the air: its distance is to
/// the shape's surface and it is panned from the shape's nearest point; a cone's direction
/// gain applies; the air's low-pass at its distance is worked out.
pub fn mix_shaped(
    listener: &Listener,
    position: Vec3,
    volume: f32,
    spatial: &Spatial,
    heard: &Heard,
    shape: &SourceShape,
    air: &AirAbsorption,
) -> SpatialMix {
    let spatial = spatial.clamped();
    let cone = shape.cone_gain(position, listener.position);
    let (position, travelled) = match heard.route {
        Some(route) => (route.via, Some(route.length)),
        None => match shape {
            SourceShape::Point | SourceShape::Cone { .. } => (position, None),
            _ => (
                shape.nearest(position, listener.position),
                Some(shape.distance(position, listener.position)),
            ),
        },
    };
    let offset = position - listener.position;
    let distance = offset.length();
    let heard_distance = travelled.unwrap_or(distance);
    let mut gain =
        volume.max(0.0) * spatial.attenuation(heard_distance) * heard.gain.clamp(0.0, 1.0) * cone;
    let (pan, rear) = if distance > 1e-6 && distance.is_finite() {
        let to = offset / distance;
        let side = to.dot(listener.right);
        let ahead = to.dot(listener.forward);
        // The angle from straight ahead, mirrored front to back: a sound behind and to the
        // left pans as one ahead and to the left.
        let angle = side.atan2(ahead.abs());
        let near = (distance / spatial.min_distance).min(1.0);
        let pan = (angle / std::f32::consts::FRAC_PI_2).clamp(-1.0, 1.0) * near;
        (pan, (-ahead).max(0.0) * near)
    } else {
        (0.0, 0.0)
    };
    gain *= 10f32.powf(REAR_DB * rear / 20.0);
    let [left, right] = stereo_gains(gain, pan);
    SpatialMix {
        gain,
        pan,
        left,
        right,
        pitch: doppler(listener, position, heard.velocity, heard.doppler),
        rear,
        air_low_pass: air.low_pass(heard_distance),
        direction: crate::hrtf::Direction::from_offset(
            offset,
            listener.right,
            listener.right.cross(listener.forward),
            listener.forward,
        ),
    }
}

/// The left and right speakers' gains for a sound at `gain` panned to `pan`: kira's own law
/// (`Frame::panned`), constant power with the middle unchanged.
pub fn stereo_gains(gain: f32, pan: f32) -> [f32; 2] {
    let pan = pan.clamp(-1.0, 1.0);
    if pan == 0.0 {
        return [gain, gain];
    }
    let mix = (pan + 1.0) * 0.5;
    let sqrt2 = std::f32::consts::SQRT_2;
    [gain * (1.0 - mix).sqrt() * sqrt2, gain * mix.sqrt() * sqrt2]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_to_the_listener_s_left_is_louder_on_the_left() {
        let listener = Listener::default();
        let left = mix(
            &listener,
            Vec3::new(-5.0, 0.0, 0.0),
            1.0,
            &Spatial::default(),
        );
        assert!(left.pan < -0.99, "{left:?}");
        assert!(left.left > left.right, "{left:?}");
        let right = mix(
            &listener,
            Vec3::new(5.0, 0.0, 0.0),
            1.0,
            &Spatial::default(),
        );
        assert!(right.right > right.left, "{right:?}");
        // Straight ahead is in the middle.
        let ahead = mix(
            &listener,
            Vec3::new(0.0, 0.0, -5.0),
            1.0,
            &Spatial::default(),
        );
        assert_eq!(ahead.left, ahead.right);
        // Turned round, the same sound is on the other side.
        let turned = Listener {
            right: -Vec3::X,
            forward: Vec3::Z,
            ..listener
        };
        let behind = mix(&turned, Vec3::new(-5.0, 0.0, 0.0), 1.0, &Spatial::default());
        assert!(behind.right > behind.left, "{behind:?}");
    }

    #[test]
    fn beyond_the_maximum_distance_is_silent_and_within_the_minimum_is_whole() {
        let spatial = Spatial {
            min_distance: 2.0,
            max_distance: 20.0,
            rolloff: Rolloff::Inverse,
        };
        let listener = Listener::default();
        for distance in [20.0, 21.0, 1000.0, f32::INFINITY] {
            let far = mix(&listener, Vec3::new(0.0, 0.0, -distance), 1.0, &spatial);
            assert_eq!(
                (far.gain, far.left, far.right),
                (0.0, 0.0, 0.0),
                "{distance}"
            );
        }
        // Ahead, so the rear cue (Phase 40c) has no part in it.
        let near = mix(&listener, Vec3::new(0.0, 0.0, -1.5), 0.8, &spatial);
        assert_eq!(near.gain, 0.8);
    }

    #[test]
    fn both_laws_fall_all_the_way_from_the_minimum_to_the_maximum() {
        for rolloff in [Rolloff::Inverse, Rolloff::Linear] {
            let spatial = Spatial {
                min_distance: 1.0,
                max_distance: 40.0,
                rolloff,
            };
            let mut last = 1.0;
            for step in 1..=40 {
                let gain = spatial.attenuation(step as f32);
                assert!(gain <= last, "{rolloff:?} at {step}: {gain} after {last}");
                last = gain;
            }
            assert_eq!(spatial.attenuation(1.0), 1.0);
            assert_eq!(spatial.attenuation(40.0), 0.0);
        }
        // The inverse law is quieter than the linear one in between, as a point source is.
        let inverse = Spatial::default().attenuation(10.0);
        let linear = Spatial {
            rolloff: Rolloff::Linear,
            ..Spatial::default()
        }
        .attenuation(10.0);
        assert!(inverse < linear, "{inverse} {linear}");
    }

    #[test]
    fn nonsense_settings_are_clamped() {
        let spatial = Spatial {
            min_distance: -3.0,
            max_distance: f32::NAN,
            rolloff: Rolloff::Linear,
        }
        .clamped();
        assert_eq!(spatial.min_distance, Spatial::MIN_DISTANCE);
        assert_eq!(spatial.max_distance, 50.0);
        let inverted = Spatial {
            min_distance: 10.0,
            max_distance: 5.0,
            rolloff: Rolloff::Inverse,
        }
        .clamped();
        assert_eq!(inverted.max_distance, 10.0);
    }

    #[test]
    fn the_pan_law_is_kira_s() {
        assert_eq!(stereo_gains(0.5, 0.0), [0.5, 0.5]);
        let [l, r] = stereo_gains(1.0, -1.0);
        assert!((l - std::f32::consts::SQRT_2).abs() < 1e-6 && r == 0.0);
        let [l, r] = stereo_gains(1.0, 0.5);
        // Constant power: the two add up to what the middle has.
        assert!((l * l + r * r - 2.0).abs() < 1e-5, "{l} {r}");
    }

    #[test]
    fn a_sound_inside_the_minimum_distance_is_pulled_to_the_middle() {
        let listener = Listener::default();
        let spatial = Spatial::default();
        let close = mix(&listener, Vec3::new(0.25, 0.0, 0.0), 1.0, &spatial);
        assert!((close.pan - 0.25).abs() < 1e-6, "{close:?}");
        let on_top = mix(&listener, Vec3::ZERO, 1.0, &spatial);
        assert_eq!(on_top.pan, 0.0);
    }

    #[test]
    fn a_source_behind_is_quieter_in_both_ears_than_one_in_front() {
        let listener = Listener::default();
        let spatial = Spatial::default();
        let front = mix(&listener, Vec3::new(0.0, 0.0, -5.0), 1.0, &spatial);
        let behind = mix(&listener, Vec3::new(0.0, 0.0, 5.0), 1.0, &spatial);
        assert!(behind.left < front.left && behind.right < front.right);
        let lost = 20.0 * (behind.left / front.left).log10();
        assert!((lost - REAR_DB).abs() < 1e-3, "{lost}");
        assert_eq!((front.rear, behind.rear), (0.0, 1.0));
        // Behind and to the left is still on the left.
        let back_left = mix(&listener, Vec3::new(-3.0, 0.0, 3.0), 1.0, &spatial);
        assert!(back_left.left > back_left.right);
    }

    #[test]
    fn the_pan_follows_the_angle_in_a_straight_line_at_equal_power() {
        let listener = Listener::default();
        let spatial = Spatial::default();
        for degrees in [0.0f32, 15.0, 30.0, 45.0, 60.0, 90.0] {
            let a = degrees.to_radians();
            let at = Vec3::new(a.sin(), 0.0, -a.cos()) * 10.0;
            let m = mix(&listener, at, 1.0, &spatial);
            assert!(
                (m.pan - degrees / 90.0).abs() < 1e-4,
                "{degrees}: {}",
                m.pan
            );
            let power = m.left * m.left + m.right * m.right;
            assert!((power - 2.0 * m.gain * m.gain).abs() < 1e-4, "{degrees}");
        }
    }

    #[test]
    fn a_source_passing_rises_then_falls_by_the_doppler_ratio() {
        let listener = Listener::default();
        let speed = 30.0;
        let velocity = Vec3::new(speed, 0.0, 0.0);
        let heard = |x: f32| {
            mix_heard(
                &listener,
                Vec3::new(x, 0.0, -2.0),
                1.0,
                &Spatial::default(),
                &Heard {
                    velocity,
                    ..Heard::default()
                },
            )
            .pitch
        };
        let (coming, abreast, going) = (heard(-400.0), heard(0.0), heard(400.0));
        assert!(coming > 1.0 && going < 1.0);
        assert!((abreast - 1.0).abs() < 1e-6, "no shift side on: {abreast}");
        // Far off the line is all but straight: c / (c - v) coming and c / (c + v) going.
        let c = SPEED_OF_SOUND;
        assert!((coming - c / (c - speed)).abs() < 1e-3, "{coming}");
        assert!((going - c / (c + speed)).abs() < 1e-3, "{going}");
        assert!((coming / going - (c + speed) / (c - speed)).abs() < 1e-3);
        // A listener moving towards a still source hears it higher too.
        let running = Listener {
            velocity: Vec3::new(0.0, 0.0, -10.0),
            ..listener
        };
        let ahead = doppler(&running, Vec3::new(0.0, 0.0, -50.0), Vec3::ZERO, 1.0);
        assert!((ahead - (c + 10.0) / c).abs() < 1e-4, "{ahead}");
        assert_eq!(
            doppler(&running, Vec3::new(0.0, 0.0, -50.0), Vec3::ZERO, 0.0),
            1.0
        );
        // Clamped to an octave.
        let fast = doppler(
            &listener,
            Vec3::new(0.0, 0.0, -50.0),
            Vec3::new(0.0, 0.0, 1000.0),
            1.0,
        );
        assert!(fast <= MAX_DOPPLER);
    }
}
