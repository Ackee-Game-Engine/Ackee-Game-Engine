//! Pose expressions and their evaluation: what an animation graph builds, and what becomes
//! of it.
//!
//! Running an animation graph does not touch a single joint. Its pose pins carry handles,
//! and each pose node adds one [`PoseExpr`] to a [`PoseArena`]: "this clip", "these two,
//! blended by that much", "whichever state that machine is in". When the graph's tick has
//! run, [`GraphState::evaluate`] walks the expression from the output and samples only what
//! it reaches. A state machine with ten states calls ten pose functions every tick -- a
//! few dozen handles -- and samples the clips of one, or of two during a cross-fade.
//!
//! What persists between ticks (a clip's time, a machine's state) lives in [`GraphState`],
//! keyed by the graph node that owns it. A node that was not reached last tick starts over
//! when it is reached again, which is what makes re-entering a state replay its clip from
//! the start. Everything is keyed and iterated in a fixed order and stepped by the tick's
//! delta alone, so the same inputs give the same poses on every machine.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_asset::animation::{AnimationClip, JointMask, Skeleton};
use glam::{Quat, Vec3};

use crate::blend_space::{weights_1d, weights_2d};
use crate::pose::{Pose, RootMotion};
use crate::state_machine::{MachineState, StateMachineDef};

/// A handle to an expression in a [`PoseArena`]. Zero is the rest pose.
pub type PoseHandle = u32;

/// The rest pose's handle.
pub const REST: PoseHandle = 0;

/// One node of a pose expression. `node` fields are graph node ids: the key of whatever
/// state the node keeps between ticks.
#[derive(Debug, Clone, PartialEq)]
pub enum PoseExpr {
    Rest,
    Clip {
        node: u32,
        clip: Arc<str>,
        speed: f32,
        looping: bool,
        start: f32,
    },
    BlendSpace {
        node: u32,
        clips: Vec<Arc<str>>,
        /// One weight per clip, already worked out from the sample positions.
        weights: Vec<f32>,
        speed: f32,
    },
    Blend {
        a: PoseHandle,
        b: PoseHandle,
        alpha: f32,
    },
    Layer {
        base: PoseHandle,
        layer: PoseHandle,
        weight: f32,
        /// The layer reaches this joint and those below it; empty reaches all of them.
        mask_root: Arc<str>,
    },
    Additive {
        base: PoseHandle,
        additive: PoseHandle,
        weight: f32,
    },
    StateMachine {
        node: u32,
        machine: Arc<str>,
        /// The pose of each state, in the machine's state order.
        states: Vec<PoseHandle>,
        /// Whether each transition's condition holds, in the machine's transition order.
        conditions: Vec<bool>,
    },
}

/// The expressions one tick of a graph built.
#[derive(Debug, Clone, PartialEq)]
pub struct PoseArena {
    nodes: Vec<PoseExpr>,
    /// What the graph's Output Pose node was given.
    pub output: PoseHandle,
    /// How much of the ragdoll the graph asked for on top of the output, if it said.
    pub ragdoll_weight: Option<f32>,
}

impl Default for PoseArena {
    fn default() -> Self {
        Self {
            nodes: vec![PoseExpr::Rest],
            output: REST,
            ragdoll_weight: None,
        }
    }
}

impl PoseArena {
    /// Empties the arena for the next tick, keeping its allocation.
    pub fn clear(&mut self) {
        self.nodes.truncate(1);
        self.output = REST;
        self.ragdoll_weight = None;
    }

    pub fn push(&mut self, expr: PoseExpr) -> PoseHandle {
        self.nodes.push(expr);
        (self.nodes.len() - 1) as PoseHandle
    }

    /// The expression behind a handle; an unknown handle is the rest pose.
    pub fn get(&self, handle: PoseHandle) -> &PoseExpr {
        self.nodes.get(handle as usize).unwrap_or(&PoseExpr::Rest)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() <= 1
    }

    /// A blend space on a line: the weights are worked out here, where the positions are.
    pub fn blend_space_1d(
        &mut self,
        node: u32,
        clips: Vec<Arc<str>>,
        positions: &[f32],
        x: f32,
        speed: f32,
    ) -> PoseHandle {
        let mut weights = weights_1d(positions, x);
        weights.resize(clips.len(), 0.0);
        self.push(PoseExpr::BlendSpace {
            node,
            clips,
            weights,
            speed,
        })
    }

    /// A blend space on a plane.
    pub fn blend_space_2d(
        &mut self,
        node: u32,
        clips: Vec<Arc<str>>,
        positions: &[[f32; 2]],
        point: [f32; 2],
        speed: f32,
    ) -> PoseHandle {
        let mut weights = weights_2d(positions, point);
        weights.resize(clips.len(), 0.0);
        self.push(PoseExpr::BlendSpace {
            node,
            clips,
            weights,
            speed,
        })
    }
}

/// A named moment in a clip: a footstep, the frame a sword connects.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipEvent {
    /// Seconds from the clip's start.
    pub time: f32,
    pub name: String,
}

/// An event a tick passed over.
#[derive(Debug, Clone, PartialEq)]
pub struct FiredEvent {
    pub clip: Arc<str>,
    pub name: String,
}

/// What a character can play: its skeleton, its clips by name, where their events are, and
/// how many morph targets a pose carries.
#[derive(Debug, Clone)]
pub struct ClipSet {
    pub skeleton: Arc<Skeleton>,
    pub clips: Arc<Vec<AnimationClip>>,
    pub morphs: usize,
    index: BTreeMap<String, usize>,
    events: BTreeMap<String, Vec<ClipEvent>>,
    /// The joint whose travel is root motion, if root motion is on.
    pub root_joint: Option<usize>,
}

impl ClipSet {
    pub fn new(skeleton: Arc<Skeleton>, clips: Arc<Vec<AnimationClip>>, morphs: usize) -> Self {
        let index = clips
            .iter()
            .enumerate()
            .rev()
            .map(|(i, clip)| (clip.name.clone(), i))
            .collect();
        Self {
            skeleton,
            clips,
            morphs,
            index,
            events: BTreeMap::new(),
            root_joint: None,
        }
    }

    /// Sets a clip's events, sorted by time.
    pub fn set_events(&mut self, clip: &str, mut events: Vec<ClipEvent>) {
        events.sort_by(|a, b| a.time.total_cmp(&b.time));
        self.events.insert(clip.to_owned(), events);
    }

    pub fn clip(&self, name: &str) -> Option<&AnimationClip> {
        self.index.get(name).map(|&i| &self.clips[i])
    }

    fn events(&self, clip: &str) -> &[ClipEvent] {
        self.events.get(clip).map_or(&[], Vec::as_slice)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Playback {
    /// Seconds into the clip, or the phase (0 to 1) of a blend space.
    time: f32,
    /// The tick this node was last reached on.
    seen: u64,
}

/// What a graph instance keeps between ticks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GraphState {
    playback: BTreeMap<u32, Playback>,
    machines: BTreeMap<u32, (MachineState, u64)>,
    tick: u64,
}

/// What one tick produced besides the pose.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TickOutput {
    pub root_motion: RootMotion,
    pub events: Vec<FiredEvent>,
}

struct Evaluation<'a> {
    arena: &'a PoseArena,
    set: &'a ClipSet,
    machines: &'a BTreeMap<String, StateMachineDef>,
    delta: f32,
    rest: Pose,
    events: Vec<FiredEvent>,
}

impl GraphState {
    /// Evaluates the arena's output for a tick of `delta` seconds.
    pub fn evaluate(
        &mut self,
        arena: &PoseArena,
        set: &ClipSet,
        machines: &BTreeMap<String, StateMachineDef>,
        delta: f32,
    ) -> (Pose, TickOutput) {
        self.tick += 1;
        let mut evaluation = Evaluation {
            arena,
            set,
            machines,
            delta: delta.max(0.0),
            rest: Pose::rest(&set.skeleton, set.morphs),
            events: Vec::new(),
        };
        let (pose, root_motion) = self.pose(&mut evaluation, arena.output, 1.0, 0);
        // What was not reached this tick is forgotten, so it starts over when it returns
        // and the maps do not grow with every node a graph ever visited.
        let tick = self.tick;
        self.playback.retain(|_, playback| playback.seen == tick);
        self.machines.retain(|_, (_, seen)| *seen == tick);
        (
            pose,
            TickOutput {
                root_motion,
                events: evaluation.events,
            },
        )
    }

    /// The state a machine node is in, for the debugger and the tests.
    pub fn machine(&self, node: u32) -> Option<&MachineState> {
        self.machines.get(&node).map(|(state, _)| state)
    }

    /// `weight` is how much of the final pose this branch can still reach: events only fire
    /// from branches that matter, and a branch that cannot be seen is not sampled.
    fn pose(
        &mut self,
        e: &mut Evaluation<'_>,
        handle: PoseHandle,
        weight: f32,
        depth: usize,
    ) -> (Pose, RootMotion) {
        // A graph cannot build a cycle (handles only point backwards), but a corrupt arena
        // could; stop rather than recurse without end.
        if depth > e.arena.len() {
            return (e.rest.clone(), RootMotion::default());
        }
        match e.arena.get(handle).clone() {
            PoseExpr::Rest => (e.rest.clone(), RootMotion::default()),
            PoseExpr::Clip {
                node,
                clip,
                speed,
                looping,
                start,
            } => {
                let Some(source) = e.set.clip(&clip) else {
                    return (e.rest.clone(), RootMotion::default());
                };
                let duration = source.duration.max(0.0);
                let from = self.playback_time(node, start.clamp(0.0, duration));
                let to = advance(from, e.delta * speed, duration, looping);
                self.playback.insert(
                    node,
                    Playback {
                        time: to,
                        seen: self.tick,
                    },
                );
                if weight > 0.0 {
                    fire(e, &clip, from, to, duration, looping && speed > 0.0);
                }
                let mut pose = Pose::sample(&e.set.skeleton, e.set.morphs, source, to);
                let motion = root_motion(e.set, source, &mut pose, from, to, looping);
                (pose, motion)
            }
            PoseExpr::BlendSpace {
                node,
                clips,
                weights,
                speed,
            } => {
                // One phase for every sample: each clip plays at the rate that keeps it in
                // step with the others, so the feet agree whatever the weights.
                let cycle: f32 = clips
                    .iter()
                    .zip(&weights)
                    .filter_map(|(clip, &w)| e.set.clip(clip).map(|c| w * c.duration.max(1e-4)))
                    .sum();
                let from = self.playback_time(node, 0.0);
                let to = if cycle > 0.0 {
                    (from + e.delta * speed / cycle).rem_euclid(1.0)
                } else {
                    from
                };
                self.playback.insert(
                    node,
                    Playback {
                        time: to,
                        seen: self.tick,
                    },
                );
                let mut out: Option<(Pose, RootMotion)> = None;
                let mut total = 0.0;
                for (clip, &w) in clips.iter().zip(&weights) {
                    let Some(source) = e.set.clip(clip).filter(|_| w > 0.0) else {
                        continue;
                    };
                    let duration = source.duration.max(0.0);
                    let (t0, t1) = (from * duration, to * duration);
                    if weight * w > 0.0 {
                        fire(e, clip, t0, t1, duration, speed > 0.0);
                    }
                    let mut pose = Pose::sample(&e.set.skeleton, e.set.morphs, source, t1);
                    let motion = root_motion(e.set, source, &mut pose, t0, t1, true);
                    total += w;
                    match &mut out {
                        None => out = Some((pose, motion)),
                        Some((blended, blended_motion)) => {
                            blended.blend(&pose, w / total);
                            blended_motion.blend(&motion, w / total);
                        }
                    }
                }
                out.unwrap_or_else(|| (e.rest.clone(), RootMotion::default()))
            }
            PoseExpr::Blend { a, b, alpha } => {
                let alpha = alpha.clamp(0.0, 1.0);
                // Both sides advance even when one is invisible: a blend that is about to
                // open should find its other clip already in motion, not frozen at zero.
                let (mut pose, mut motion) = self.pose(e, a, weight * (1.0 - alpha), depth + 1);
                let (other, other_motion) = self.pose(e, b, weight * alpha, depth + 1);
                pose.blend(&other, alpha);
                motion.blend(&other_motion, alpha);
                (pose, motion)
            }
            PoseExpr::Layer {
                base,
                layer,
                weight: layer_weight,
                mask_root,
            } => {
                let layer_weight = layer_weight.clamp(0.0, 1.0);
                let (mut pose, motion) = self.pose(e, base, weight, depth + 1);
                let (over, _) = self.pose(e, layer, weight * layer_weight, depth + 1);
                let mask = match e.set.skeleton.joint_index(&mask_root) {
                    Some(root) => JointMask::subtree(&e.set.skeleton, root),
                    None => JointMask::all(e.set.skeleton.joints.len()),
                };
                pose.blend_masked(&over, layer_weight, &mask);
                // The legs decide where the character goes; a layer never moves the root.
                (pose, motion)
            }
            PoseExpr::Additive {
                base,
                additive,
                weight: additive_weight,
            } => {
                let (mut pose, motion) = self.pose(e, base, weight, depth + 1);
                let (over, _) = self.pose(e, additive, weight * additive_weight, depth + 1);
                pose.add(&over, &e.rest, additive_weight);
                (pose, motion)
            }
            PoseExpr::StateMachine {
                node,
                machine,
                states,
                conditions,
            } => {
                let Some(def) = e.machines.get(&*machine) else {
                    return (e.rest.clone(), RootMotion::default());
                };
                let resumed = self
                    .machines
                    .get(&node)
                    .filter(|(_, seen)| *seen + 1 == self.tick)
                    .map(|(state, _)| state.clone());
                let mut state = resumed.unwrap_or_else(|| MachineState::enter(def));
                // Whether the current state has played out, as far as last tick knew.
                let remaining = states
                    .get(state.current)
                    .map_or(f32::INFINITY, |&h| self.remaining(e, h, 0));
                state.step(def, &conditions, remaining, e.delta);
                self.machines.insert(node, (state.clone(), self.tick));

                let pose_of = |this: &mut Self, e: &mut Evaluation<'_>, index: usize, w: f32| {
                    let handle = states.get(index).copied().unwrap_or(REST);
                    this.pose(e, handle, w, depth + 1)
                };
                match state.fade() {
                    Some((from, alpha)) => {
                        let (mut pose, mut motion) = pose_of(self, e, from, weight * (1.0 - alpha));
                        let (to, to_motion) = pose_of(self, e, state.current, weight * alpha);
                        pose.blend(&to, alpha);
                        motion.blend(&to_motion, alpha);
                        (pose, motion)
                    }
                    None => pose_of(self, e, state.current, weight),
                }
            }
        }
    }

    fn playback_time(&self, node: u32, start: f32) -> f32 {
        self.playback
            .get(&node)
            .filter(|playback| playback.seen + 1 == self.tick)
            .map_or(start, |playback| playback.time)
    }

    /// The longest time any clip under `handle` that does not loop still has to run, as of
    /// the last tick; infinite if everything loops. An automatic transition waits for this.
    fn remaining(&self, e: &Evaluation<'_>, handle: PoseHandle, depth: usize) -> f32 {
        if depth > e.arena.len() {
            return f32::INFINITY;
        }
        let both = |a: f32, b: f32| match (a.is_finite(), b.is_finite()) {
            (true, true) => a.max(b),
            (true, false) => a,
            _ => b,
        };
        match e.arena.get(handle) {
            PoseExpr::Clip {
                node,
                clip,
                looping: false,
                speed,
                start,
                ..
            } => {
                let duration = e.set.clip(clip).map_or(0.0, |c| c.duration);
                let time = self.playback_time(*node, *start);
                (duration - time).max(0.0) / speed.abs().max(1e-4)
            }
            PoseExpr::Blend { a, b, .. } => both(
                self.remaining(e, *a, depth + 1),
                self.remaining(e, *b, depth + 1),
            ),
            PoseExpr::Layer { base, .. } | PoseExpr::Additive { base, .. } => {
                self.remaining(e, *base, depth + 1)
            }
            PoseExpr::StateMachine { node, states, .. } => self
                .machines
                .get(node)
                .and_then(|(state, _)| states.get(state.current))
                .map_or(f32::INFINITY, |&h| self.remaining(e, h, depth + 1)),
            _ => f32::INFINITY,
        }
    }
}

fn advance(time: f32, step: f32, duration: f32, looping: bool) -> f32 {
    if duration <= 0.0 {
        return 0.0;
    }
    let next = time + step;
    if looping {
        next.rem_euclid(duration)
    } else {
        next.clamp(0.0, duration)
    }
}

/// Fires the events in `(from, to]`, or across the loop point when the clip wrapped.
fn fire(e: &mut Evaluation<'_>, clip: &Arc<str>, from: f32, to: f32, duration: f32, wraps: bool) {
    let events = e.set.events(clip);
    if events.is_empty() {
        return;
    }
    let mut push = |low: f32, high: f32, inclusive_low: bool| {
        for event in events {
            let after = if inclusive_low {
                event.time >= low
            } else {
                event.time > low
            };
            if after && event.time <= high {
                e.events.push(FiredEvent {
                    clip: clip.clone(),
                    name: event.name.clone(),
                });
            }
        }
    };
    if to >= from {
        push(from, to, false);
    } else if wraps {
        push(from, duration, false);
        push(0.0, to, true);
    }
}

/// Takes the root joint's travel between two times out of the pose and returns it. The
/// root keeps its height and whatever rotation is not about the vertical; what is removed
/// is what a character controller should be doing instead.
fn root_motion(
    set: &ClipSet,
    clip: &AnimationClip,
    pose: &mut Pose,
    from: f32,
    to: f32,
    looping: bool,
) -> RootMotion {
    let Some(root) = set.root_joint else {
        return RootMotion::default();
    };
    let at = |time: f32| {
        let mut joints = set.skeleton.rest_pose();
        clip.sample(time, &mut joints);
        joints[root]
    };
    let (start, end) = (at(0.0), at(clip.duration));
    let (a, b) = (at(from), at(to));
    let flat = |v: Vec3| Vec3::new(v.x, 0.0, v.z);
    let yaw = |q: Quat| {
        let forward = q * Vec3::NEG_Z;
        Quat::from_rotation_y(f32::atan2(-forward.x, -forward.z))
    };
    let mut translation = flat(b.translation - a.translation);
    let mut rotation = yaw(b.rotation) * yaw(a.rotation).inverse();
    if looping && to < from {
        // Wrapped: the rest of the clip, then the start of the next pass.
        translation =
            flat(end.translation - a.translation) + flat(b.translation - start.translation);
        rotation = yaw(b.rotation)
            * yaw(start.rotation).inverse()
            * yaw(end.rotation)
            * yaw(a.rotation).inverse();
    }
    // The pose stands where the clip started, facing the way it started.
    if let Some(joint) = pose.joints.get_mut(root) {
        joint.translation = Vec3::new(
            start.translation.x,
            joint.translation.y,
            start.translation.z,
        );
        joint.rotation =
            (yaw(start.rotation) * yaw(joint.rotation).inverse() * joint.rotation).normalize();
    }
    // Into the space the character faced at `from`.
    let facing = yaw(a.rotation).inverse();
    RootMotion {
        translation: facing * translation,
        rotation: rotation.normalize(),
    }
}
