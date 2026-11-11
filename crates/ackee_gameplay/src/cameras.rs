//! Gameplay cameras (Phase 87c): rigs as data, shakes and modifiers over them, and blends
//! between view targets.
//!
//! - **Rigs** ([`RigDesc`], a `camera_rig` scene section or a `*.camera.ron`): first person,
//!   follow, orbit, and a spring arm whose arm shortens against what it would pass through
//!   (the engine answers the probe with a sphere cast) and grows back with lag.
//! - **Shakes** ([`ShakeDesc`]): position and rotation offsets from seeded value noise, faded
//!   out at the end. The noise is integer hashing and smoothstep, no clock and no random state,
//!   so a shake is the same numbers in every run.
//! - **Modifiers** ([`ModifierDesc`]): a field-of-view kick and a local offset, blended in and
//!   out over their time.
//! - **Blends** ([`CameraDirector`]): from whatever was shown to a new view target over a time,
//!   linear or eased.
//!
//! Every function here is arithmetic on its inputs and the fixed step: the engine steps rigs on
//! the fixed tick, in entity order, after the physics, so a replay moves the camera the same,
//! bit for bit.

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

/// The suffix of a camera rig file.
pub const CAMERA_SUFFIX: &str = ".camera.ron";

/// What a camera shows: where it is, which way it looks and how wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub position: Vec3,
    pub rotation: Quat,
    /// Vertical field of view, degrees.
    pub fov: f32,
}

impl Default for View {
    fn default() -> Self {
        Self {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            fov: 60.0,
        }
    }
}

impl View {
    /// Part way from `self` to `other`: positions and fields of view linearly, rotations along
    /// the shorter arc.
    pub fn lerp(&self, other: &View, t: f32) -> View {
        View {
            position: self.position.lerp(other.position, t),
            rotation: self.rotation.slerp(other.rotation, t).normalize(),
            fov: self.fov + (other.fov - self.fov) * t,
        }
    }

    /// The exact bits, for hashing replays.
    pub fn bits(&self) -> [u32; 8] {
        [
            self.position.x.to_bits(),
            self.position.y.to_bits(),
            self.position.z.to_bits(),
            self.rotation.x.to_bits(),
            self.rotation.y.to_bits(),
            self.rotation.z.to_bits(),
            self.rotation.w.to_bits(),
            self.fov.to_bits(),
        ]
    }
}

/// How a rig places the camera relative to its target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RigMode {
    /// At the target's eye, looking where the player looks.
    FirstPerson {
        /// Above the target's origin, metres.
        #[serde(default = "eye_height")]
        eye: f32,
    },
    /// At an offset in the target's frame, looking at a point above it, catching up with lag.
    Follow {
        offset: [f32; 3],
        #[serde(default)]
        look_height: f32,
        /// Seconds to close most of the gap (0 is at once).
        #[serde(default)]
        lag: f32,
    },
    /// Round the target at a distance and height, turning at a speed.
    Orbit {
        distance: f32,
        #[serde(default)]
        height: f32,
        /// Degrees a second.
        #[serde(default)]
        speed: f32,
    },
    /// Back along the view from a pivot above the target, on an arm that shortens against
    /// what it would pass through and grows back with lag.
    SpringArm {
        /// Metres.
        length: f32,
        /// The pivot above the target's origin, metres.
        #[serde(default = "eye_height")]
        pivot: f32,
        /// Sideways from the pivot, in the view's frame (over the shoulder).
        #[serde(default)]
        shoulder: f32,
        /// The probe's radius, metres.
        #[serde(default = "probe_radius")]
        radius: f32,
        /// Seconds the arm takes to grow back most of the way (0 is at once).
        #[serde(default)]
        lag: f32,
        /// The shortest the arm gets.
        #[serde(default = "min_arm")]
        min_length: f32,
    },
}

fn eye_height() -> f32 {
    1.6
}

fn probe_radius() -> f32 {
    0.2
}

fn min_arm() -> f32 {
    0.3
}

fn default_fov() -> f32 {
    60.0
}

fn pitch_limits() -> [f32; 2] {
    [-80.0, 80.0]
}

/// A camera rig: how it places the camera, its field of view and how it is turned.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RigDesc {
    pub mode: RigMode,
    #[serde(default = "default_fov")]
    pub fov: f32,
    /// Input axes that turn it (yaw, then pitch), read each fixed step, and degrees a second
    /// at full deflection. Left out, only gameplay turns it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_axes: Option<(String, String)>,
    #[serde(default = "turn_speed")]
    pub turn_speed: f32,
    /// Degrees, below and above level.
    #[serde(default = "pitch_limits")]
    pub pitch_limits: [f32; 2],
    /// Starting yaw and pitch, degrees.
    #[serde(default)]
    pub yaw: f32,
    #[serde(default)]
    pub pitch: f32,
}

fn turn_speed() -> f32 {
    120.0
}

impl RigDesc {
    pub fn parse(text: &str) -> Result<Self, String> {
        let desc: Self = ron::from_str(text).map_err(|e| e.to_string())?;
        desc.check()?;
        Ok(desc)
    }

    /// Whether its numbers make sense.
    pub fn check(&self) -> Result<(), String> {
        let positive = |name: &str, v: f32| {
            if v.is_finite() && v >= 0.0 {
                Ok(())
            } else {
                Err(format!("`{name}` must be zero or more"))
            }
        };
        if !(self.fov.is_finite() && self.fov > 1.0 && self.fov < 179.0) {
            return Err("`fov` must be between 1 and 179 degrees".into());
        }
        if self.pitch_limits[0] > self.pitch_limits[1] {
            return Err("`pitch_limits` go from low to high".into());
        }
        match &self.mode {
            RigMode::FirstPerson { .. } => Ok(()),
            RigMode::Follow { lag, .. } => positive("lag", *lag),
            RigMode::Orbit { distance, .. } => positive("distance", *distance),
            RigMode::SpringArm {
                length,
                radius,
                lag,
                min_length,
                ..
            } => {
                positive("length", *length)?;
                positive("radius", *radius)?;
                positive("lag", *lag)?;
                positive("min_length", *min_length)
            }
        }
    }
}

/// Where the rig's target is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub position: Vec3,
    pub rotation: Quat,
}

/// A sphere cast for a spring arm: from, to and radius in; how far it got before touching
/// something, `None` for nothing in the way.
pub type Probe<'a> = &'a mut dyn FnMut(Vec3, Vec3, f32) -> Option<f32>;

/// A rig's state between steps.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rig {
    /// Radians.
    pub yaw: f32,
    pub pitch: f32,
    /// A spring arm's length now.
    pub arm: Option<f32>,
    /// Where a follow camera is now.
    pub position: Option<Vec3>,
}

/// The share of a gap closed over `step` with lag `lag` seconds: `1 - e^(-step/lag)`, 1
/// without lag.
fn catch_up(step: f32, lag: f32) -> f32 {
    if lag <= 0.0 {
        1.0
    } else {
        1.0 - (-step / lag).exp()
    }
}

/// The rotation that looks from `from` at `at`, level, with Y up; identity when they meet.
pub fn look_at(from: Vec3, at: Vec3) -> Quat {
    let forward = at - from;
    let Some(forward) = forward.try_normalize() else {
        return Quat::IDENTITY;
    };
    let yaw = (-forward.x).atan2(-forward.z);
    let pitch = forward.y.clamp(-1.0, 1.0).asin();
    Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0)
}

impl Rig {
    /// A rig at its desc's starting angles.
    pub fn new(desc: &RigDesc) -> Self {
        Self {
            yaw: desc.yaw.to_radians(),
            pitch: desc.pitch.to_radians(),
            arm: None,
            position: None,
        }
    }

    /// Turns the rig by `yaw` and `pitch` degrees, within its limits.
    pub fn turn(&mut self, desc: &RigDesc, yaw: f32, pitch: f32) {
        self.yaw += yaw.to_radians();
        self.pitch = (self.pitch + pitch.to_radians()).clamp(
            desc.pitch_limits[0].to_radians(),
            desc.pitch_limits[1].to_radians(),
        );
    }

    /// The rig's rotation from its yaw and pitch.
    pub fn rotation(&self) -> Quat {
        Quat::from_euler(EulerRot::YXZ, self.yaw, self.pitch, 0.0)
    }

    /// One fixed step: where the camera is and how it looks.
    pub fn update(&mut self, desc: &RigDesc, target: Target, probe: Probe<'_>, step: f32) -> View {
        match &desc.mode {
            RigMode::FirstPerson { eye } => View {
                position: target.position + Vec3::Y * *eye,
                rotation: self.rotation(),
                fov: desc.fov,
            },
            RigMode::Follow {
                offset,
                look_height,
                lag,
            } => {
                let desired = target.position + target.rotation * Vec3::from_array(*offset);
                let position = match self.position {
                    Some(now) => now + (desired - now) * catch_up(step, *lag),
                    None => desired,
                };
                self.position = Some(position);
                View {
                    position,
                    rotation: look_at(position, target.position + Vec3::Y * *look_height),
                    fov: desc.fov,
                }
            }
            RigMode::Orbit {
                distance,
                height,
                speed,
            } => {
                self.yaw += speed.to_radians() * step;
                let around = Quat::from_rotation_y(self.yaw);
                let position =
                    target.position + around * Vec3::new(0.0, 0.0, *distance) + Vec3::Y * *height;
                View {
                    position,
                    rotation: look_at(position, target.position),
                    fov: desc.fov,
                }
            }
            RigMode::SpringArm {
                length,
                pivot,
                shoulder,
                radius,
                lag,
                min_length,
            } => {
                let rotation = self.rotation();
                let origin = target.position + Vec3::Y * *pivot + rotation * Vec3::X * *shoulder;
                let back = rotation * Vec3::Z;
                let reach = probe(origin, origin + back * *length, *radius)
                    .map_or(*length, |hit| hit.clamp(0.0, *length))
                    .max(min_length.min(*length));
                // Shorter at once (never through a wall), longer with lag.
                let arm = match self.arm {
                    Some(now) if reach > now => now + (reach - now) * catch_up(step, *lag),
                    _ => reach,
                };
                self.arm = Some(arm);
                View {
                    position: origin + back * arm,
                    rotation,
                    fov: desc.fov,
                }
            }
        }
    }
}

/// `*.shake.ron` or a shake gameplay starts: offsets from seeded noise for a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShakeDesc {
    /// Seconds.
    pub duration: f32,
    /// Noise cycles a second.
    #[serde(default = "shake_frequency")]
    pub frequency: f32,
    /// Metres along the camera's right, up and back.
    #[serde(default)]
    pub position: [f32; 3],
    /// Degrees of pitch, yaw and roll.
    #[serde(default)]
    pub rotation: [f32; 3],
    /// Seconds at the end it fades out over.
    #[serde(default)]
    pub blend_out: f32,
    #[serde(default)]
    pub seed: u32,
}

fn shake_frequency() -> f32 {
    12.0
}

/// A 32-bit integer hash (lowbias32): the same in every language that does integer arithmetic.
fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// Value noise in -1..1 at `t`, smooth between whole numbers, for one seeded channel.
pub fn noise(seed: u32, t: f32) -> f32 {
    let cell = t.floor();
    let f = t - cell;
    let i = cell as i32 as u32;
    let at = |i: u32| (hash(seed.wrapping_mul(0x9e37_79b9) ^ i) >> 8) as f32 / 8_388_608.0 - 1.0;
    let (a, b) = (at(i), at(i.wrapping_add(1)));
    let s = f * f * (3.0 - 2.0 * f);
    a + (b - a) * s
}

/// A shake running.
#[derive(Debug, Clone, PartialEq)]
pub struct Shake {
    pub desc: ShakeDesc,
    pub time: f32,
    /// Scales it (an explosion's distance).
    pub scale: f32,
}

impl Shake {
    fn weight(&self) -> f32 {
        let left = self.desc.duration - self.time;
        if left <= 0.0 {
            0.0
        } else if self.desc.blend_out > 0.0 && left < self.desc.blend_out {
            left / self.desc.blend_out
        } else {
            1.0
        }
    }

    /// The offset now: position in the camera's frame and a rotation. Public for the
    /// cinematic rigs' handheld shake (Phase 81b).
    pub fn offset(&self) -> (Vec3, Quat) {
        let w = self.weight() * self.scale;
        let t = self.time * self.desc.frequency;
        let channel = |i: u32| noise(self.desc.seed.wrapping_add(i), t) * w;
        let p = self.desc.position;
        let r = self.desc.rotation;
        let position = Vec3::new(p[0] * channel(0), p[1] * channel(1), p[2] * channel(2));
        let rotation = Quat::from_euler(
            EulerRot::YXZ,
            (r[1] * channel(4)).to_radians(),
            (r[0] * channel(3)).to_radians(),
            (r[2] * channel(5)).to_radians(),
        );
        (position, rotation)
    }
}

/// A modifier over the view: a field-of-view kick and an offset, blended in and out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModifierDesc {
    /// Degrees added to the field of view.
    #[serde(default)]
    pub fov: f32,
    /// Metres in the camera's frame.
    #[serde(default)]
    pub offset: [f32; 3],
    /// Seconds in all; 0 lasts until it is taken away.
    #[serde(default)]
    pub duration: f32,
    #[serde(default)]
    pub blend_in: f32,
    #[serde(default)]
    pub blend_out: f32,
}

/// A modifier in force.
#[derive(Debug, Clone, PartialEq)]
pub struct Modifier {
    pub id: u64,
    pub desc: ModifierDesc,
    pub time: f32,
    /// Taken away: blending out from this time.
    pub leaving: Option<f32>,
}

impl Modifier {
    fn weight(&self) -> f32 {
        let d = &self.desc;
        let mut w = if d.blend_in > 0.0 {
            (self.time / d.blend_in).min(1.0)
        } else {
            1.0
        };
        let ends = match self.leaving {
            Some(at) => Some(at + d.blend_out),
            None if d.duration > 0.0 => Some(d.duration),
            None => None,
        };
        if let Some(end) = ends {
            let left = end - self.time;
            if left <= 0.0 {
                return 0.0;
            }
            if d.blend_out > 0.0 && left < d.blend_out {
                w *= left / d.blend_out;
            }
        }
        w
    }

    fn done(&self) -> bool {
        match self.leaving {
            Some(at) => self.time >= at + self.desc.blend_out,
            None => self.desc.duration > 0.0 && self.time >= self.desc.duration,
        }
    }
}

/// How a blend between view targets eases.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlendCurve {
    #[default]
    Linear,
    /// Slow at both ends (smoothstep).
    EaseInOut,
    /// Fast, then slow.
    EaseOut,
}

impl BlendCurve {
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseInOut => t * t * (3.0 - 2.0 * t),
            Self::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
        }
    }
}

/// A blend in progress: from a view caught when it started.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blend {
    pub from: View,
    pub duration: f32,
    pub elapsed: f32,
    pub curve: BlendCurve,
}

/// Which view target is shown, the blend to it, and the shakes and modifiers over it: one per
/// player's camera.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CameraDirector {
    /// The view target, by whatever the engine calls it (an entity's bits).
    pub target: Option<u64>,
    pub blend: Option<Blend>,
    shakes: Vec<Shake>,
    modifiers: Vec<Modifier>,
    next_modifier: u64,
    /// The view last shown.
    pub shown: Option<View>,
}

impl CameraDirector {
    /// Shows `target` from now, blending from what is shown over `duration` seconds.
    pub fn set_target(&mut self, target: u64, duration: f32, curve: BlendCurve) {
        if self.target == Some(target) {
            return;
        }
        self.target = Some(target);
        self.blend = match self.shown {
            Some(from) if duration > 0.0 => Some(Blend {
                from,
                duration,
                elapsed: 0.0,
                curve,
            }),
            _ => None,
        };
    }

    pub fn shake(&mut self, desc: ShakeDesc, scale: f32) {
        self.shakes.push(Shake {
            desc,
            time: 0.0,
            scale,
        });
    }

    /// Adds a modifier; its id.
    pub fn add_modifier(&mut self, desc: ModifierDesc) -> u64 {
        self.next_modifier += 1;
        self.modifiers.push(Modifier {
            id: self.next_modifier,
            desc,
            time: 0.0,
            leaving: None,
        });
        self.next_modifier
    }

    /// Takes a modifier away, blending it out. Whether it was there.
    pub fn remove_modifier(&mut self, id: u64) -> bool {
        match self.modifiers.iter_mut().find(|m| m.id == id) {
            Some(m) => {
                m.leaving.get_or_insert(m.time);
                true
            }
            None => false,
        }
    }

    pub fn shakes(&self) -> &[Shake] {
        &self.shakes
    }

    pub fn modifiers(&self) -> &[Modifier] {
        &self.modifiers
    }

    /// One fixed step: the target's view blended from where the blend started, then the
    /// modifiers and shakes over it, in the order they were added. What to show.
    pub fn update(&mut self, target_view: View, step: f32) -> View {
        let mut view = target_view;
        if let Some(blend) = &mut self.blend {
            blend.elapsed += step;
            let t = if blend.duration > 0.0 {
                blend.elapsed / blend.duration
            } else {
                1.0
            };
            if t >= 1.0 {
                self.blend = None;
            } else {
                view = blend.from.lerp(&target_view, blend.curve.apply(t));
            }
        }
        for modifier in &mut self.modifiers {
            modifier.time += step;
            let w = modifier.weight();
            view.fov += modifier.desc.fov * w;
            view.position += view.rotation * (Vec3::from_array(modifier.desc.offset) * w);
        }
        self.modifiers.retain(|m| !m.done());
        for shake in &mut self.shakes {
            shake.time += step;
            let (position, rotation) = shake.offset();
            view.position += view.rotation * position;
            view.rotation = (view.rotation * rotation).normalize();
        }
        self.shakes.retain(|s| s.time < s.desc.duration);
        self.shown = Some(view);
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rig(text: &str) -> RigDesc {
        RigDesc::parse(text).unwrap()
    }

    fn at(x: f32, z: f32) -> Target {
        Target {
            position: Vec3::new(x, 0.0, z),
            rotation: Quat::IDENTITY,
        }
    }

    #[test]
    fn a_spring_arm_shortens_against_a_wall_at_once_and_grows_back_with_lag() {
        let desc = rig("(mode: SpringArm(length: 4.0, pivot: 1.5, lag: 0.2))");
        let mut state = Rig::new(&desc);
        let mut wall: Option<f32> = None;
        let step = 1.0 / 60.0;
        let mut probe = |_: Vec3, _: Vec3, _: f32| wall;
        let view = state.update(&desc, at(0.0, 0.0), &mut probe, step);
        assert_eq!(
            view.position,
            Vec3::new(0.0, 1.5, 4.0),
            "behind, looking -Z"
        );
        wall = Some(1.0);
        let mut probe = |_: Vec3, _: Vec3, _: f32| wall;
        let view = state.update(&desc, at(0.0, 0.0), &mut probe, step);
        assert_eq!(view.position.z, 1.0, "never through the wall");
        let mut probe = |_: Vec3, _: Vec3, _: f32| None;
        let view = state.update(&desc, at(0.0, 0.0), &mut probe, step);
        assert!(
            view.position.z > 1.0 && view.position.z < 1.5,
            "{}",
            view.position.z
        );
        for _ in 0..120 {
            state.update(&desc, at(0.0, 0.0), &mut probe, step);
        }
        assert!((state.arm.unwrap() - 4.0).abs() < 1e-3);
        // Pitch is held within its limits.
        state.turn(&desc, 90.0, -200.0);
        assert!((state.pitch.to_degrees() + 80.0).abs() < 1e-3);
    }

    #[test]
    fn first_person_follow_and_orbit_place_the_camera() {
        let fp = rig("(mode: FirstPerson(eye: 1.7), yaw: 90.0)");
        let mut state = Rig::new(&fp);
        let mut probe = |_: Vec3, _: Vec3, _: f32| None;
        let view = state.update(&fp, at(1.0, 2.0), &mut probe, 0.1);
        assert_eq!(view.position, Vec3::new(1.0, 1.7, 2.0));
        assert!(
            (view.rotation * Vec3::NEG_Z - Vec3::NEG_X).length() < 1e-5,
            "yawed left"
        );

        let follow = rig("(mode: Follow(offset: (0.0, 2.0, 5.0), look_height: 1.0, lag: 0.5))");
        let mut state = Rig::new(&follow);
        let first = state.update(&follow, at(0.0, 0.0), &mut probe, 0.1);
        assert_eq!(first.position, Vec3::new(0.0, 2.0, 5.0));
        let second = state.update(&follow, at(0.0, -10.0), &mut probe, 0.1);
        assert!(
            second.position.z < 5.0 && second.position.z > -5.0,
            "lagging"
        );

        let orbit = rig("(mode: Orbit(distance: 3.0, height: 1.0, speed: 90.0))");
        let mut state = Rig::new(&orbit);
        let mut last = Vec3::ZERO;
        for _ in 0..10 {
            last = state.update(&orbit, at(0.0, 0.0), &mut probe, 0.1).position;
        }
        assert!((Vec3::new(last.x, 0.0, last.z).length() - 3.0).abs() < 1e-4);
        assert!((state.yaw.to_degrees() - 90.0).abs() < 1e-3);
    }

    #[test]
    fn blends_ease_from_what_was_shown() {
        let mut director = CameraDirector::default();
        let a = View::default();
        let b = View {
            position: Vec3::new(10.0, 0.0, 0.0),
            fov: 90.0,
            ..View::default()
        };
        director.set_target(1, 0.0, BlendCurve::Linear);
        assert_eq!(director.update(a, 0.1), a);
        director.set_target(2, 1.0, BlendCurve::EaseInOut);
        let halfway = (0..5).map(|_| director.update(b, 0.1)).last().unwrap();
        assert!((halfway.position.x - 5.0).abs() < 1e-4, "{halfway:?}");
        assert!((halfway.fov - 75.0).abs() < 1e-3);
        for _ in 0..5 {
            director.update(b, 0.1);
        }
        assert!(director.blend.is_none());
        assert_eq!(director.update(b, 0.1), b);
    }

    #[test]
    fn shakes_and_modifiers_fade_and_replay_the_same() {
        let run = || {
            let mut director = CameraDirector::default();
            director.set_target(1, 0.0, BlendCurve::Linear);
            director.shake(
                ShakeDesc {
                    duration: 0.5,
                    frequency: 15.0,
                    position: [0.1, 0.1, 0.0],
                    rotation: [2.0, 1.0, 0.5],
                    blend_out: 0.2,
                    seed: 7,
                },
                1.0,
            );
            let kick = director.add_modifier(ModifierDesc {
                fov: 10.0,
                offset: [0.0, 0.0, 0.5],
                duration: 0.0,
                blend_in: 0.1,
                blend_out: 0.1,
            });
            let mut views = Vec::new();
            for step in 0..60 {
                if step == 30 {
                    assert!(director.remove_modifier(kick));
                }
                views.push(director.update(View::default(), 1.0 / 60.0).bits());
            }
            assert!(director.shakes().is_empty() && director.modifiers().is_empty());
            views
        };
        let first = run();
        assert_eq!(first, run(), "bit for bit");
        assert_ne!(first[10], View::default().bits(), "shaken");
        assert_eq!(first[59], View::default().bits(), "and still again");
        // Noise stays in range and is continuous.
        for i in 0..1000 {
            let t = i as f32 * 0.013;
            let n = noise(3, t);
            assert!((-1.0..=1.0).contains(&n));
            assert!((noise(3, t + 1e-4) - n).abs() < 0.01);
        }
    }

    #[test]
    fn bad_rigs_are_refused() {
        assert!(RigDesc::parse("(mode: SpringArm(length: -1.0))").is_err());
        assert!(RigDesc::parse("(mode: FirstPerson(), fov: 400.0)").is_err());
        assert!(RigDesc::parse("(mode: FirstPerson(), pitch_limits: (10.0, -10.0))").is_err());
        let desc = rig(r#"(mode: FirstPerson(), look_axes: Some(("LookX", "LookY")))"#);
        assert_eq!(desc.look_axes.unwrap().0, "LookX");
    }
}
