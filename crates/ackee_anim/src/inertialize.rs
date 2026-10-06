//! Inertialization: switching to a new animation at once and hiding the jump with an offset
//! that decays to nothing.
//!
//! A cross-fade plays two animations for the length of the fade and mixes them. An
//! inertialization plays only the new one: on the tick it starts, the difference between what
//! was on screen and the new animation (per joint, in rotation, translation and scale, per
//! morph weight, and in the root's travel) is taken as an offset and added back, and the
//! offset then decays to zero over the transition's duration along a quintic that starts at
//! the offset's own velocity and ends with no velocity and no acceleration. The pose is
//! continuous in position and in velocity, and only one animation is sampled.
//!
//! **Velocity matching takes a tick.** The offset's velocity is the outgoing animation's
//! velocity less the incoming one's, and the incoming animation's velocity is only known once
//! it has played a second tick. So the tick a transition fires shows the outgoing pose
//! exactly, and the next one starts the decay from the outgoing pose carried on at its
//! velocity. The decay still ends on the tick a cross-fade of the same duration would.
//!
//! The decay, for an offset `x0` moving at `v0`, `t` seconds into a decay of `T`, with
//! `s = t / T`:
//!
//! ```text
//! x(t) = (1 - s)^4 * (x0 * (1 + 4s) + v0 * t)
//! ```
//!
//! which is the quintic with `x(0) = x0`, `x'(0) = v0` and `x(T) = x'(T) = x''(T) = 0` whose
//! starting acceleration is `(-8 v0 T - 20 x0) / T^2` (Bollo, *Inertialization*, GDC 2018).
//! It is linear in the offset, so it works on vectors as it stands, and rotations decay as
//! the rotation vector of their offset. Everything is `f32` in a fixed order, so it repeats
//! to the bit.

use glam::{Quat, Vec3};

use crate::pose::{Pose, RootMotion};

/// What is left of an offset `x0` moving at `v0`, `t` seconds into a decay of `span`.
fn decay(x0: Vec3, v0: Vec3, t: f32, span: f32) -> Vec3 {
    if span <= 0.0 || t >= span {
        return Vec3::ZERO;
    }
    let s = (t / span).max(0.0);
    let keep = (1.0 - s) * (1.0 - s) * (1.0 - s) * (1.0 - s);
    (x0 * (1.0 + 4.0 * s) + v0 * t) * keep
}

fn decay_scalar(x0: f32, v0: f32, t: f32, span: f32) -> f32 {
    decay(Vec3::new(x0, 0.0, 0.0), Vec3::new(v0, 0.0, 0.0), t, span).x
}

/// The rotation taking `from` to `to`, as a rotation vector (axis times angle), the short way.
fn rotation_between(to: Quat, from: Quat) -> Vec3 {
    let mut q = (to * from.inverse()).normalize();
    if q.w < 0.0 {
        q = -q;
    }
    q.to_scaled_axis()
}

/// One value per animated quantity of a pose: what an offset, or a velocity, is made of.
#[derive(Debug, Clone, PartialEq, Default)]
struct Channels {
    rotation: Vec<Vec3>,
    translation: Vec<Vec3>,
    scale: Vec<Vec3>,
    morphs: Vec<f32>,
    root_translation: Vec3,
    root_rotation: Vec3,
}

impl Channels {
    /// `a - b`.
    fn difference(a: &(Pose, RootMotion), b: &(Pose, RootMotion)) -> Self {
        let joints = a.0.joints.iter().zip(&b.0.joints);
        Self {
            rotation: joints
                .clone()
                .map(|(a, b)| rotation_between(a.rotation, b.rotation))
                .collect(),
            translation: joints
                .clone()
                .map(|(a, b)| a.translation - b.translation)
                .collect(),
            scale: joints.map(|(a, b)| a.scale - b.scale).collect(),
            morphs: a
                .0
                .morphs
                .iter()
                .zip(&b.0.morphs)
                .map(|(a, b)| a - b)
                .collect(),
            root_translation: a.1.translation - b.1.translation,
            root_rotation: rotation_between(a.1.rotation, b.1.rotation),
        }
    }

    /// `(a - b) / delta`: how fast a pose moved over a tick, or nothing if no time passed.
    fn velocity(a: &(Pose, RootMotion), b: &(Pose, RootMotion), delta: f32) -> Self {
        let mut out = Self::difference(a, b);
        let inverse = if delta > 0.0 { 1.0 / delta } else { 0.0 };
        out.scale_by(inverse);
        out
    }

    fn scale_by(&mut self, k: f32) {
        for v in self
            .rotation
            .iter_mut()
            .chain(&mut self.translation)
            .chain(&mut self.scale)
        {
            *v *= k;
        }
        for m in &mut self.morphs {
            *m *= k;
        }
        self.root_translation *= k;
        self.root_rotation *= k;
    }

    fn minus(mut self, other: &Self) -> Self {
        let pairs = self
            .rotation
            .iter_mut()
            .zip(&other.rotation)
            .chain(self.translation.iter_mut().zip(&other.translation))
            .chain(self.scale.iter_mut().zip(&other.scale));
        for (a, b) in pairs {
            *a -= *b;
        }
        for (a, b) in self.morphs.iter_mut().zip(&other.morphs) {
            *a -= *b;
        }
        self.root_translation -= other.root_translation;
        self.root_rotation -= other.root_rotation;
        self
    }
}

/// `pose` carried on for `delta` seconds at `velocity`.
fn extrapolate(pose: &(Pose, RootMotion), velocity: &Channels, delta: f32) -> (Pose, RootMotion) {
    let (mut out, motion) = pose.clone();
    for (index, joint) in out.joints.iter_mut().enumerate() {
        if let Some(w) = velocity.rotation.get(index) {
            joint.rotation = (Quat::from_scaled_axis(*w * delta) * joint.rotation).normalize();
        }
        if let Some(v) = velocity.translation.get(index) {
            joint.translation += *v * delta;
        }
        if let Some(v) = velocity.scale.get(index) {
            joint.scale += *v * delta;
        }
    }
    for (weight, v) in out.morphs.iter_mut().zip(&velocity.morphs) {
        *weight += v * delta;
    }
    // The root's travel is already a rate: it carries on as it was.
    (out, motion)
}

/// A transition that fired this tick: the pose shown and how fast it was moving, and the
/// first pose of what replaces it.
#[derive(Debug, Clone, PartialEq)]
struct Started {
    source: (Pose, RootMotion),
    velocity: Channels,
    target: (Pose, RootMotion),
    duration: f32,
    elapsed: f32,
}

/// An offset decaying.
#[derive(Debug, Clone, PartialEq)]
struct Offset {
    x0: Channels,
    v0: Channels,
    /// Seconds since the transition fired, counted as a cross-fade counts them.
    elapsed: f32,
    /// `elapsed` when the decay began, one tick after the transition fired.
    start: f32,
    duration: f32,
}

impl Offset {
    fn apply(&self, pose: &mut (Pose, RootMotion)) {
        let t = self.elapsed - self.start;
        let span = self.duration - self.start;
        let (x, v) = (&self.x0, &self.v0);
        for (index, joint) in pose.0.joints.iter_mut().enumerate() {
            if let (Some(x0), Some(v0)) = (x.rotation.get(index), v.rotation.get(index)) {
                let offset = decay(*x0, *v0, t, span);
                joint.rotation = (Quat::from_scaled_axis(offset) * joint.rotation).normalize();
            }
            if let (Some(x0), Some(v0)) = (x.translation.get(index), v.translation.get(index)) {
                joint.translation += decay(*x0, *v0, t, span);
            }
            if let (Some(x0), Some(v0)) = (x.scale.get(index), v.scale.get(index)) {
                joint.scale += decay(*x0, *v0, t, span);
            }
        }
        for (index, weight) in pose.0.morphs.iter_mut().enumerate() {
            if let (Some(x0), Some(v0)) = (x.morphs.get(index), v.morphs.get(index)) {
                *weight += decay_scalar(*x0, *v0, t, span);
            }
        }
        pose.1.translation += decay(x.root_translation, v.root_translation, t, span);
        let turn = decay(x.root_rotation, v.root_rotation, t, span);
        pose.1.rotation = (Quat::from_scaled_axis(turn) * pose.1.rotation).normalize();
    }
}

/// The inertialization of one node: a state machine, or a motion-matching player.
///
/// Every tick, [`Inertializer::output`] takes the pose the node's animation gives (what the
/// offset rides on) and returns what to show; on a tick where the node switches,
/// [`Inertializer::start`] takes what was shown and the new animation's first pose; and
/// [`Inertializer::shown`] remembers the tick's output, whose change from one tick to the next
/// is the velocity a later transition starts from.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Inertializer {
    last: Option<(Pose, RootMotion)>,
    started: Option<Box<Started>>,
    offset: Option<Box<Offset>>,
}

impl Inertializer {
    /// Whether an offset is decaying, or a transition has just fired.
    pub fn active(&self) -> bool {
        self.started.is_some() || self.offset.is_some()
    }

    /// The pose to show for `riding`: a transition that fired last tick starts its decay
    /// here, and what is left of the offset is added and moved on by `delta`.
    pub fn output(&mut self, mut riding: (Pose, RootMotion), delta: f32) -> (Pose, RootMotion) {
        if let Some(started) = self.started.take() {
            let elapsed = started.elapsed + delta;
            self.offset = (elapsed < started.duration).then(|| {
                // Where the outgoing pose would be now, had it carried on, less where the
                // incoming one is; moving at the outgoing velocity less the incoming one.
                let carried = extrapolate(&started.source, &started.velocity, delta);
                let incoming = Channels::velocity(&riding, &started.target, delta);
                Box::new(Offset {
                    x0: Channels::difference(&carried, &riding),
                    v0: started.velocity.clone().minus(&incoming),
                    elapsed,
                    start: elapsed,
                    duration: started.duration,
                })
            });
        } else if let Some(offset) = &mut self.offset {
            offset.elapsed += delta;
            if offset.elapsed >= offset.duration {
                self.offset = None;
            }
        }
        if let Some(offset) = &self.offset {
            offset.apply(&mut riding);
        }
        riding
    }

    /// Starts a transition: `shown` is this tick's output (from [`Inertializer::output`]),
    /// `target` the first pose of what replaces it. A transition still decaying is folded in,
    /// since `shown` already carries it.
    pub fn start(
        &mut self,
        shown: &(Pose, RootMotion),
        target: (Pose, RootMotion),
        duration: f32,
        delta: f32,
    ) {
        self.offset = None;
        if duration <= 0.0 {
            self.started = None;
            return;
        }
        let velocity = match &self.last {
            Some(last) if last.0.joints.len() == shown.0.joints.len() => {
                Channels::velocity(shown, last, delta)
            }
            // Nothing shown before: at rest.
            _ => Channels::velocity(shown, shown, delta),
        };
        self.started = Some(Box::new(Started {
            source: shown.clone(),
            velocity,
            target,
            duration,
            elapsed: 0.0,
        }));
    }

    /// Remembers what was shown this tick.
    pub fn shown(&mut self, output: &(Pose, RootMotion)) {
        match &mut self.last {
            Some(last) => last.clone_from(output),
            None => self.last = Some(output.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_decay_starts_at_the_offset_and_its_velocity_and_ends_at_rest() {
        let (x0, v0, span) = (Vec3::new(1.0, -2.0, 0.5), Vec3::new(-3.0, 1.0, 0.0), 0.4);
        assert_eq!(decay(x0, v0, 0.0, span), x0);
        let h = 1e-4;
        let slope = (decay(x0, v0, h, span) - x0) / h;
        assert!(slope.abs_diff_eq(v0, 0.05), "{slope}");
        assert_eq!(decay(x0, v0, span, span), Vec3::ZERO);
        let near_end = decay(x0, v0, span - h, span);
        assert!(near_end.length() < 1e-6, "{near_end}");
        // With no velocity it never overshoots.
        let mut previous = 1.0;
        for step in 1..=40 {
            let x = decay_scalar(1.0, 0.0, step as f32 * 0.01, span);
            assert!(x <= previous && x >= 0.0);
            previous = x;
        }
    }
}
