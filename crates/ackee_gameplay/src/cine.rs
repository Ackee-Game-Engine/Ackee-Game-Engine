//! Cinematic camera rigs (Phase 81b): rails, cranes, look-at and handheld shakes, and focus
//! that follows a target, as a film crew rigs a camera.
//!
//! - **Rails** ([`RailDesc`]): a dolly track through points, a centripetal Catmull-Rom spline walked by
//!   distance, so a `position` from 0 to 1 that a sequence keys at an even rate moves the
//!   camera at an even speed whatever the spacing of the points.
//! - **Cranes** ([`CraneDesc`]): an arm from a base (on the rail when there is one) turned by
//!   a yaw, raised by a lift and as long as its arm, all three keyable.
//! - **Look-at** ([`LookAtDesc`]): the camera turned toward a target, catching up with lag.
//! - **Focus** ([`FocusDesc`]): the lens focused at the target's distance along the view, for
//!   Phase 19's physical camera and its depth of field.
//! - **Shakes**: Phase 87c's seeded [`ShakeDesc`] noise, held for as long as the rig runs and
//!   scaled by a keyable amount.
//!
//! Like the gameplay rigs, everything here is arithmetic on its inputs and the fixed step,
//! with no clock and no random state, so a sequence driving a rig moves the camera the same,
//! bit for bit, in every run.

use glam::{EulerRot, Quat, Vec3};
use serde::{Deserialize, Serialize};

use crate::cameras::{Shake, ShakeDesc, look_at};

/// Samples a rail's spline is measured with, per span between two points.
const RAIL_SAMPLES: usize = 32;

/// A dolly track: the camera's base moves along a Catmull-Rom spline through `points`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RailDesc {
    /// World positions, metres, in order along the track. Two or more.
    pub points: Vec<[f32; 3]>,
    /// Whether the track closes back on its first point.
    #[serde(default)]
    pub closed: bool,
}

/// A rail measured: the spline's samples and the distance along it to each.
#[derive(Debug, Clone, PartialEq)]
pub struct Rail {
    samples: Vec<Vec3>,
    distances: Vec<f32>,
}

impl RailDesc {
    /// The rail measured, or `None` with fewer than two points.
    pub fn measure(&self) -> Option<Rail> {
        let points: Vec<Vec3> = self.points.iter().map(|p| Vec3::from_array(*p)).collect();
        if points.len() < 2 {
            return None;
        }
        let n = points.len();
        let spans = if self.closed { n } else { n - 1 };
        // An open track's ends continue in a straight line, so its first and last spans have
        // a neighbour to bend toward.
        let at = |i: isize| -> Vec3 {
            if self.closed {
                return points[i.rem_euclid(n as isize) as usize];
            }
            let last = n as isize - 1;
            match i {
                i if i < 0 => points[0] * 2.0 - points[1],
                i if i > last => points[n - 1] * 2.0 - points[n - 2],
                i => points[i as usize],
            }
        };
        let mut samples = Vec::with_capacity(spans * RAIL_SAMPLES + 1);
        for span in 0..spans as isize {
            let (p0, p1, p2, p3) = (at(span - 1), at(span), at(span + 1), at(span + 2));
            for s in 0..RAIL_SAMPLES {
                let t = s as f32 / RAIL_SAMPLES as f32;
                samples.push(catmull_rom(p0, p1, p2, p3, t));
            }
        }
        samples.push(match self.closed {
            true => points[0],
            false => points[n - 1],
        });
        let mut distances = Vec::with_capacity(samples.len());
        let mut total = 0.0f32;
        distances.push(0.0);
        for pair in samples.windows(2) {
            total += pair[0].distance(pair[1]);
            distances.push(total);
        }
        Some(Rail { samples, distances })
    }
}

/// The centripetal Catmull-Rom point a share `u` of the way from `p1` to `p2` (Barry and
/// Goldman's form, knots spaced by the square root of the distance): it passes through the
/// points without the loops and overshoots the uniform spline makes where they are unevenly
/// spaced.
fn catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f32) -> Vec3 {
    let knot = |a: Vec3, b: Vec3, t: f32| t + a.distance(b).sqrt().max(1e-4);
    let t0 = 0.0;
    let t1 = knot(p0, p1, t0);
    let t2 = knot(p1, p2, t1);
    let t3 = knot(p2, p3, t2);
    let t = t1 + (t2 - t1) * u;
    let mix = |a: Vec3, b: Vec3, ta: f32, tb: f32| {
        a * ((tb - t) / (tb - ta)) + b * ((t - ta) / (tb - ta))
    };
    let a1 = mix(p0, p1, t0, t1);
    let a2 = mix(p1, p2, t1, t2);
    let a3 = mix(p2, p3, t2, t3);
    let b1 = mix(a1, a2, t0, t2);
    let b2 = mix(a2, a3, t1, t3);
    mix(b1, b2, t1, t2)
}

impl Rail {
    /// How long the track is, metres.
    pub fn length(&self) -> f32 {
        self.distances.last().copied().unwrap_or(0.0)
    }

    /// Where along the track a share `position` of its length is (clamped to 0..1, or
    /// wrapped on a closed track by the caller), and which way the track runs there.
    pub fn sample(&self, position: f32) -> (Vec3, Vec3) {
        let length = self.length();
        let wanted = position.clamp(0.0, 1.0) * length;
        let i = self
            .distances
            .partition_point(|&d| d <= wanted)
            .clamp(1, self.samples.len() - 1);
        let (a, b) = (self.samples[i - 1], self.samples[i]);
        let span = self.distances[i] - self.distances[i - 1];
        let f = match span > 0.0 {
            true => (wanted - self.distances[i - 1]) / span,
            false => 0.0,
        };
        let direction = (b - a).try_normalize().unwrap_or(Vec3::NEG_Z);
        (a.lerp(b, f), direction)
    }
}

/// A crane: an arm from a base, the camera at its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CraneDesc {
    /// Where the crane stands, metres; on a rail, the rail's point is the base instead.
    #[serde(default)]
    pub base: [f32; 3],
    /// The arm's pivot above the base, metres.
    #[serde(default)]
    pub height: f32,
    /// The arm's length, metres (keyable as `crane_arm`).
    pub arm: f32,
    /// Degrees the arm is turned about the vertical, 0 along -Z (keyable as `crane_yaw`).
    #[serde(default)]
    pub yaw: f32,
    /// Degrees the arm is raised above level (keyable as `crane_lift`).
    #[serde(default)]
    pub lift: f32,
}

impl CraneDesc {
    /// The end of the arm from a base, turned and raised as given.
    pub fn place(&self, base: Vec3, yaw: f32, lift: f32, arm: f32) -> Vec3 {
        let direction =
            Quat::from_euler(EulerRot::YXZ, yaw.to_radians(), lift.to_radians(), 0.0) * Vec3::NEG_Z;
        base + Vec3::Y * self.height + direction * arm.max(0.0)
    }
}

/// The camera turned toward a target.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookAtDesc {
    /// The target entity, by path from the scene's top (as a sequence names one).
    pub target: String,
    /// Metres added to the target's position in its own frame (a head above a body's origin).
    #[serde(default)]
    pub offset: [f32; 3],
    /// Seconds the aim takes to close most of the gap (0 is at once).
    #[serde(default)]
    pub lag: f32,
}

/// The lens focused on a target (the camera's physical settings, Phase 19).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FocusDesc {
    /// The target entity, by path.
    pub target: String,
    /// Metres added to the distance (keyable as `focus_offset`): a pull in front of or behind
    /// the target.
    #[serde(default)]
    pub offset: f32,
    /// Seconds the focus takes to close most of the gap (0 is at once): a focus puller's hand.
    #[serde(default)]
    pub lag: f32,
}

/// A `cine_camera` section: how a cinematic camera is rigged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CineRigDesc {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rail: Option<RailDesc>,
    /// Where along the rail the camera starts, 0 to 1 (keyable as `rail_position`).
    pub rail_position: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crane: Option<CraneDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look_at: Option<LookAtDesc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus: Option<FocusDesc>,
    /// A handheld shake held for as long as the rig runs (its `duration` is ignored), scaled
    /// by `shake_scale`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shake: Option<ShakeDesc>,
    #[serde(skip_serializing_if = "is_one")]
    pub shake_scale: f32,
}

fn is_one(value: &f32) -> bool {
    *value == 1.0
}

impl Default for CineRigDesc {
    fn default() -> Self {
        Self {
            rail: None,
            rail_position: 0.0,
            crane: None,
            look_at: None,
            focus: None,
            shake: None,
            shake_scale: 1.0,
        }
    }
}

impl CineRigDesc {
    /// Whether its numbers make sense.
    pub fn check(&self) -> Result<(), String> {
        if let Some(rail) = &self.rail
            && rail.points.len() < 2
        {
            return Err("a rail needs two points or more".into());
        }
        if let Some(rail) = &self.rail
            && rail.points.iter().flatten().any(|v| !v.is_finite())
        {
            return Err("a rail's points must be numbers".into());
        }
        let positive = |name: &str, v: f32| match v.is_finite() && v >= 0.0 {
            true => Ok(()),
            false => Err(format!("`{name}` must be zero or more")),
        };
        if let Some(crane) = &self.crane {
            positive("arm", crane.arm)?;
        }
        if let Some(look) = &self.look_at {
            positive("lag", look.lag)?;
        }
        if let Some(focus) = &self.focus {
            positive("lag", focus.lag)?;
        }
        Ok(())
    }
}

/// What a rig's keyable numbers are now: the desc's, until a sequence or gameplay writes them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CineControls {
    pub rail_position: f32,
    pub crane_yaw: f32,
    pub crane_lift: f32,
    pub crane_arm: f32,
    pub focus_offset: f32,
    pub shake_scale: f32,
}

impl CineControls {
    pub fn of(desc: &CineRigDesc) -> Self {
        Self {
            rail_position: desc.rail_position,
            crane_yaw: desc.crane.as_ref().map_or(0.0, |c| c.yaw),
            crane_lift: desc.crane.as_ref().map_or(0.0, |c| c.lift),
            crane_arm: desc.crane.as_ref().map_or(0.0, |c| c.arm),
            focus_offset: desc.focus.as_ref().map_or(0.0, |f| f.offset),
            shake_scale: desc.shake_scale,
        }
    }
}

impl Default for CineControls {
    fn default() -> Self {
        Self::of(&CineRigDesc::default())
    }
}

/// A rig's state between steps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CineRig {
    rail: Option<Rail>,
    /// The aim a look-at with lag has reached.
    aim: Option<Quat>,
    /// The focus distance a focus with lag has reached.
    focus: Option<f32>,
    /// Seconds the rig has run, for the shake's noise.
    pub time: f32,
}

/// What the world tells a rig each step.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CineInputs {
    /// Where the camera is now (its own transform, which a rig without rail or crane keeps).
    pub position: Vec3,
    pub rotation: Quat,
    /// The look-at target's position, its offset applied, where there is one.
    pub look_target: Option<Vec3>,
    /// The focus target's position, where there is one.
    pub focus_target: Option<Vec3>,
}

/// What a rig gives back: where the camera goes, which way it looks, and the focus distance
/// for its lens (where it has a focus target).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CineOutput {
    pub position: Vec3,
    pub rotation: Quat,
    pub focus_distance: Option<f32>,
}

/// The share of a gap closed over `step` with lag `lag` seconds.
fn catch_up(step: f32, lag: f32) -> f32 {
    if lag <= 0.0 {
        1.0
    } else {
        1.0 - (-step / lag).exp()
    }
}

impl CineRig {
    pub fn new(desc: &CineRigDesc) -> Self {
        Self {
            rail: desc.rail.as_ref().and_then(RailDesc::measure),
            ..Self::default()
        }
    }

    /// The rail measured, where the rig has one.
    pub fn rail(&self) -> Option<&Rail> {
        self.rail.as_ref()
    }

    /// One fixed step of the rig.
    pub fn update(
        &mut self,
        desc: &CineRigDesc,
        controls: &CineControls,
        inputs: CineInputs,
        step: f32,
    ) -> CineOutput {
        self.time += step;
        // The base: the rail's point, else the crane's own base, else where the camera is.
        let rail = self.rail.as_ref().map(|r| r.sample(controls.rail_position));
        let mut position = match (&rail, &desc.crane) {
            (Some((point, _)), _) => *point,
            (None, Some(crane)) => Vec3::from_array(crane.base),
            (None, None) => inputs.position,
        };
        if let Some(crane) = &desc.crane {
            position = crane.place(
                position,
                controls.crane_yaw,
                controls.crane_lift,
                controls.crane_arm,
            );
        }
        // The aim: at the target, eased by the lag; else the camera's own.
        let mut rotation = inputs.rotation;
        if let (Some(look), Some(target)) = (&desc.look_at, inputs.look_target) {
            let wanted = look_at(position, target);
            let aim = match self.aim {
                Some(aim) => aim.slerp(wanted, catch_up(step, look.lag)).normalize(),
                None => wanted,
            };
            self.aim = Some(aim);
            rotation = aim;
        }
        // The focus: the target's distance along the view, before the shake moves the view.
        let focus_distance = match (&desc.focus, inputs.focus_target) {
            (Some(focus), Some(target)) => {
                let forward = rotation * Vec3::NEG_Z;
                let wanted = ((target - position).dot(forward) + controls.focus_offset).max(0.05);
                let reached = match self.focus {
                    Some(at) => at + (wanted - at) * catch_up(step, focus.lag),
                    None => wanted,
                };
                self.focus = Some(reached);
                Some(reached)
            }
            _ => None,
        };
        // The shake, in the camera's frame.
        if let Some(shake) = &desc.shake {
            let running = Shake {
                desc: ShakeDesc {
                    duration: f32::MAX,
                    blend_out: 0.0,
                    ..shake.clone()
                },
                time: self.time,
                scale: controls.shake_scale,
            };
            let (offset, turn) = running.offset();
            position += rotation * offset;
            rotation = (rotation * turn).normalize();
        }
        CineOutput {
            position,
            rotation,
            focus_distance,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rail(points: &[[f32; 3]]) -> Rail {
        RailDesc {
            points: points.to_vec(),
            closed: false,
        }
        .measure()
        .unwrap()
    }

    #[test]
    fn a_rail_runs_through_its_points_at_an_even_speed() {
        // Points unevenly spaced on a line: the spline is the line, walked by distance.
        let rail = rail(&[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [10.0, 0.0, 0.0]]);
        assert!((rail.length() - 10.0).abs() < 1e-3, "{}", rail.length());
        let (start, _) = rail.sample(0.0);
        let (end, _) = rail.sample(1.0);
        assert!(start.distance(Vec3::ZERO) < 1e-5 && end.distance(Vec3::X * 10.0) < 1e-4);
        // A quarter of the way along is a quarter of the length, not a quarter of the points.
        let (quarter, direction) = rail.sample(0.25);
        assert!((quarter.x - 2.5).abs() < 0.05, "{quarter}");
        assert!(direction.distance(Vec3::X) < 1e-3);
    }

    #[test]
    fn a_crane_turns_raises_and_reaches() {
        let crane = CraneDesc {
            base: [0.0, 0.0, 0.0],
            height: 2.0,
            arm: 4.0,
            yaw: 0.0,
            lift: 0.0,
        };
        let level = crane.place(Vec3::ZERO, 0.0, 0.0, 4.0);
        assert!(level.distance(Vec3::new(0.0, 2.0, -4.0)) < 1e-5, "{level}");
        let raised = crane.place(Vec3::ZERO, 90.0, 30.0, 4.0);
        // Turned a quarter to the left (-X) and raised: up by sin 30, out by cos 30.
        assert!((raised.y - 4.0).abs() < 1e-4, "{raised}");
        assert!(
            (raised.x + 4.0 * 30f32.to_radians().cos()).abs() < 1e-4,
            "{raised}"
        );
    }

    #[test]
    fn look_at_and_focus_follow_the_target_with_lag() {
        let desc = CineRigDesc {
            look_at: Some(LookAtDesc {
                target: "Hero".into(),
                lag: 0.5,
                ..Default::default()
            }),
            focus: Some(FocusDesc {
                target: "Hero".into(),
                offset: 0.0,
                lag: 0.0,
            }),
            ..Default::default()
        };
        let controls = CineControls::of(&desc);
        let mut rig = CineRig::new(&desc);
        let inputs = |target: Vec3| CineInputs {
            position: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            look_target: Some(target),
            focus_target: Some(target),
        };
        let first = rig.update(
            &desc,
            &controls,
            inputs(Vec3::new(0.0, 0.0, -5.0)),
            1.0 / 60.0,
        );
        assert!(first.rotation.angle_between(Quat::IDENTITY) < 1e-5);
        assert!((first.focus_distance.unwrap() - 5.0).abs() < 1e-5);
        // The target steps to the side: the aim follows part way, the focus at once.
        let moved = rig.update(
            &desc,
            &controls,
            inputs(Vec3::new(5.0, 0.0, -5.0)),
            1.0 / 60.0,
        );
        let full = look_at(Vec3::ZERO, Vec3::new(5.0, 0.0, -5.0));
        let turned = moved.rotation.angle_between(Quat::IDENTITY);
        assert!(turned > 0.0 && turned < full.angle_between(Quat::IDENTITY));
        let forward = moved.rotation * Vec3::NEG_Z;
        let want = Vec3::new(5.0, 0.0, -5.0).dot(forward);
        assert!((moved.focus_distance.unwrap() - want).abs() < 1e-4);
    }

    #[test]
    fn a_shake_is_the_same_numbers_every_run_and_nothing_at_scale_zero() {
        let desc = CineRigDesc {
            shake: Some(ShakeDesc {
                duration: 0.0,
                frequency: 8.0,
                position: [0.05, 0.05, 0.0],
                rotation: [1.0, 1.0, 0.5],
                blend_out: 0.0,
                seed: 7,
            }),
            ..Default::default()
        };
        let inputs = CineInputs {
            position: Vec3::new(1.0, 2.0, 3.0),
            rotation: Quat::IDENTITY,
            look_target: None,
            focus_target: None,
        };
        let run = |scale: f32| {
            let mut rig = CineRig::new(&desc);
            let controls = CineControls {
                shake_scale: scale,
                ..CineControls::of(&desc)
            };
            (0..90)
                .map(|_| rig.update(&desc, &controls, inputs, 1.0 / 60.0))
                .collect::<Vec<_>>()
        };
        assert_eq!(run(1.0), run(1.0));
        assert!(run(1.0).iter().any(|o| o.position != inputs.position));
        assert!(run(0.0).iter().all(|o| o.position == inputs.position));
    }
}
