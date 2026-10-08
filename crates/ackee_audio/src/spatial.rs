//! Positional sound (Phase 31a): how loud a sound at a point is in each speaker.
//!
//! A sound with a place is heard from the [`Listener`] (the engine puts it on the active camera
//! every frame). Two things change with where it is:
//!
//! - **Distance.** Full volume within [`Spatial::min_distance`], silent beyond
//!   [`Spatial::max_distance`], and between them the [`Rolloff`] law.
//! - **Direction.** The pan is the sine of the angle from straight ahead towards the
//!   listener's right, so a sound to the left is in the left speaker; a sound closer than the
//!   minimum distance is pulled towards the middle, so walking through one does not snap it
//!   from ear to ear.
//!
//! The gains here are what the device plays: [`stereo_gains`] is kira's own panning law
//! (`Frame::panned`), so a test that reads them reads what reaches the speakers. Everything is
//! plain `f32` arithmetic with no device, so it is tested without one.

use ackee_core::math::Vec3;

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
}

impl Rolloff {
    /// The ABI's number for it (`ACKEE_ROLLOFF_*`).
    pub fn index(self) -> u8 {
        match self {
            Rolloff::Inverse => 0,
            Rolloff::Linear => 1,
        }
    }

    /// The law a number names; the inverse law for one that names none.
    pub fn from_index(index: u8) -> Rolloff {
        match index {
            1 => Rolloff::Linear,
            _ => Rolloff::Inverse,
        }
    }

    /// The name a report line prints.
    pub fn name(self) -> &'static str {
        match self {
            Rolloff::Inverse => "inverse",
            Rolloff::Linear => "linear",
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
            Rolloff::Inverse => {
                // min/d falls from 1 at the minimum to min/max at the maximum; taking that floor
                // off and scaling back up keeps the law's shape and lands on silence.
                let floor = min / max;
                ((min / distance - floor) / (1.0 - floor)).clamp(0.0, 1.0)
            }
        }
    }
}

/// Where a positional sound is heard from: the active camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    /// The listener's right, a unit vector: what the pan is measured against.
    pub right: Vec3,
}

impl Default for Listener {
    /// At the origin with +X on its right, as a camera with no rotation is.
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            right: Vec3::X,
        }
    }
}

/// What a positional sound sounds like where the listener is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialMix {
    /// The volume after distance, before panning.
    pub gain: f32,
    /// -1 hard left, 0 the middle, 1 hard right.
    pub pan: f32,
    /// The left and right speakers' gains: [`stereo_gains`] of the two above.
    pub left: f32,
    pub right: f32,
}

/// How a sound reaches the listener when it is not straight through the air (Phase 40b): the way
/// through the rooms' open portals, and how much a wall is in the way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heard {
    /// The way through the rooms: heard from `via` (the first portal), `length` metres in all.
    pub route: Option<Route>,
    /// What occlusion leaves of its volume, linear: 1 for nothing in the way.
    pub gain: f32,
}

impl Default for Heard {
    fn default() -> Self {
        Self {
            route: None,
            gain: 1.0,
        }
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
    let spatial = spatial.clamped();
    let (position, travelled) = match heard.route {
        Some(route) => (route.via, Some(route.length)),
        None => (position, None),
    };
    let offset = position - listener.position;
    let distance = offset.length();
    let gain = volume.max(0.0)
        * spatial.attenuation(travelled.unwrap_or(distance))
        * heard.gain.clamp(0.0, 1.0);
    let pan = if distance > 1e-6 && distance.is_finite() {
        let side = (offset / distance).dot(listener.right).clamp(-1.0, 1.0);
        // Pulled towards the middle inside the minimum distance.
        side * (distance / spatial.min_distance).min(1.0)
    } else {
        0.0
    };
    let [left, right] = stereo_gains(gain, pan);
    SpatialMix {
        gain,
        pan,
        left,
        right,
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
            let far = mix(&listener, Vec3::new(0.0, 0.0, distance), 1.0, &spatial);
            assert_eq!(
                (far.gain, far.left, far.right),
                (0.0, 0.0, 0.0),
                "{distance}"
            );
        }
        let near = mix(&listener, Vec3::new(0.0, 0.0, 1.5), 0.8, &spatial);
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
}
