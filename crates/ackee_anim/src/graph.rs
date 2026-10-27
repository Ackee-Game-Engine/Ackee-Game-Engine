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
//!
//! **Keeping in step.** A blend space advances one phase for all its clips. Where every clip
//! it is playing has the same [sync markers](crate::sync), the phase runs through the
//! markers' segments, so the clips' feet land together however differently their contacts
//! are spaced; otherwise it is normalized time. A *sync group* does the same across nodes:
//! clips and blend spaces naming the same group share one phase, which the member with the
//! most weight last tick (the leader) advances, so a state machine's walk fading to a run
//! keeps step, and a state entered in a group starts at the group's phase rather than at
//! its start. A node with no group and clips with no markers play exactly as before.

use std::collections::BTreeMap;
use std::sync::Arc;

use ackee_asset::animation::{AnimationClip, JointMask, Skeleton};
use glam::{Mat4, Quat, Vec3};

use crate::blend_space::{weights_1d, weights_2d};
use crate::constraints::{ConstraintKind, aim, chain_between, constrain, spline_ik};
use crate::curve::FloatCurve;
use crate::fbik::{Effector, EffectorGoal, FullBodyRig, Goal};
use crate::ik::{ModelPose, SpringChain};
use crate::inertialize::Inertializer;
use crate::montage::{Montage, MontageEnd, MontageResult};
use crate::motion_matching::{Candidate, MotionDatabase};
use crate::notify::{NotifyPhase, NotifyState, notify_name};
use crate::pose::{Pose, RootMotion};
use crate::state_machine::{Blending, MachineState, StateMachineDef};
use crate::sync::{SyncMarker, SyncTrack, advance_segments, foot_markers};

/// A handle to an expression in a [`PoseArena`]. Zero is the rest pose.
pub type PoseHandle = u32;

/// The rest pose's handle.
pub const REST: PoseHandle = 0;

/// How quickly a motion-matching node expects the character to take up a new velocity:
/// halfway in this many seconds.
pub const MATCH_HALFLIFE: f32 = 0.2;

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
        /// The sync group the clip plays in, if any.
        sync_group: Option<Arc<str>>,
    },
    BlendSpace {
        node: u32,
        clips: Vec<Arc<str>>,
        /// One weight per clip, already worked out from the sample positions.
        weights: Vec<f32>,
        speed: f32,
        sync_group: Option<Arc<str>>,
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
    /// Where a montage may play (Phase 42d): `source` passed through, with whatever montage
    /// gameplay played into the slot `name` layered over it under the subtree of `mask_root`
    /// (all of the skeleton if empty or unknown).
    Slot {
        source: PoseHandle,
        name: Arc<str>,
        mask_root: Arc<str>,
    },
    StateMachine {
        node: u32,
        machine: Arc<str>,
        /// The pose of each state, in the machine's state order.
        states: Vec<PoseHandle>,
        /// Whether each transition's condition holds, in the machine's transition order.
        conditions: Vec<bool>,
    },
    /// Plays the frame of `database` that best continues the pose along the trajectory
    /// asked for (see [`crate::motion_matching`]).
    MotionMatch {
        node: u32,
        database: Arc<MotionDatabase>,
        /// The velocity wanted on the ground: x and z of the character's space, m/s.
        velocity: [f32; 2],
        /// The direction wanted, x and z of the character's space; zero faces along
        /// `velocity`.
        facing: [f32; 2],
        /// Seconds between searches.
        interval: f32,
        /// How much less a match must cost than carrying on for the node to switch to it.
        bias: f32,
        /// Seconds a switch inertializes over.
        blend: f32,
    },
    /// An aim offset (Phase 80f): single-frame poses placed by yaw and pitch (`positions`,
    /// as a 2D blend space places clips), blended at `point` and added over `base` relative
    /// to the first frame of `reference`, the pose looking straight ahead.
    AimOffset {
        node: u32,
        base: PoseHandle,
        clips: Vec<Arc<str>>,
        positions: Vec<[f32; 2]>,
        point: [f32; 2],
        reference: Arc<str>,
        weight: f32,
    },
    /// Distance matching (Phase 80f): `clip` played at the time its root has travelled
    /// `distance` (`start`), or has `distance` left to travel (a stop), never going back; the
    /// root's travel stays out of the pose, since the character is moved by gameplay.
    DistanceMatch {
        node: u32,
        clip: Arc<str>,
        distance: f32,
        start: bool,
    },
    /// Orientation warping (Phase 80f): the hips turned `angle` radians about the vertical
    /// and the torso turned back, so the legs follow the movement and the chest the aim.
    OrientationWarp {
        node: u32,
        source: PoseHandle,
        angle: f32,
        weight: f32,
    },
    /// Slope warping (Phase 80f): the feet put on the slope with `normal` (the character's
    /// space) and the pelvis lowered for the downhill leg.
    SlopeWarp {
        node: u32,
        source: PoseHandle,
        normal: Vec3,
        weight: f32,
    },
    /// Full-body IK (Phase 65b): `source` corrected so that each effector given (in the
    /// character's model space, with its weight) is reached, the body moving and the spine
    /// bending to get there. With `pin_feet`, feet without an effector of their own hold
    /// where `source` put them.
    FullBodyIk {
        node: u32,
        source: PoseHandle,
        effectors: Vec<(Effector, Vec3, f32)>,
        pin_feet: bool,
    },
    /// The chain from `root` down to `tip` laid along a curve to `target` (model space).
    SplineIk {
        node: u32,
        source: PoseHandle,
        root: Arc<str>,
        tip: Arc<str>,
        target: Vec3,
        weight: f32,
    },
    /// `joint` turned so that its `axis` (in its own space) points at `target` (model space).
    Aim {
        node: u32,
        source: PoseHandle,
        joint: Arc<str>,
        axis: Vec3,
        target: Vec3,
        weight: f32,
    },
    /// `joint` held to `target` (another joint) as `kind` says.
    Constraint {
        node: u32,
        source: PoseHandle,
        kind: ConstraintKind,
        joint: Arc<str>,
        target: Arc<str>,
        weight: f32,
    },
    /// The chain from `root` down to `tip` swinging on springs: ears, straps, antennae. Its
    /// motion is kept between ticks under `node`, in world space, so walking and turning swing
    /// it.
    Spring {
        node: u32,
        source: PoseHandle,
        root: Arc<str>,
        tip: Arc<str>,
        stiffness: f32,
        damping: f32,
        /// Metres per second squared, downwards.
        gravity: f32,
        weight: f32,
    },
}

/// What one rig node did on the last tick (Phase 65c), for the editor's rig debugger: the
/// pose's joints in model space before and after it, where its effectors were and where they
/// were going, and the lines between what it constrains.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RigStep {
    pub node: u32,
    /// The node's title: `Full Body IK`, `Spline IK`, `Aim`, `Constraint` or `Spring`.
    pub kind: &'static str,
    pub before: Vec<Vec3>,
    pub after: Vec<Vec3>,
    /// Each effector or target: where its joint ended and where it was asked to be.
    pub effectors: Vec<(Vec3, Vec3)>,
    /// Each constraint: from the joint to what holds it.
    pub lines: Vec<(Vec3, Vec3)>,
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
            sync_group: None,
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
            sync_group: None,
        })
    }

    /// Puts the clip or blend space behind `handle` in a sync group (an empty name is none).
    pub fn set_sync_group(&mut self, handle: PoseHandle, group: &str) {
        let group = (!group.is_empty()).then(|| Arc::from(group));
        if let Some(PoseExpr::Clip { sync_group, .. } | PoseExpr::BlendSpace { sync_group, .. }) =
            self.nodes.get_mut(handle as usize)
        {
            *sync_group = group;
        }
    }

    /// The member of `group` that graph node `node` built this tick, if it did.
    fn member(&self, group: &str, node: u32) -> Option<PoseHandle> {
        self.nodes
            .iter()
            .position(|expr| match expr {
                PoseExpr::Clip {
                    node: n,
                    sync_group: Some(g),
                    ..
                }
                | PoseExpr::BlendSpace {
                    node: n,
                    sync_group: Some(g),
                    ..
                } => *n == node && **g == *group,
                _ => false,
            })
            .map(|index| index as PoseHandle)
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

/// What a character can play: its skeleton, its clips by name, where their events and sync
/// markers are, and how many morph targets a pose carries.
#[derive(Debug, Clone)]
pub struct ClipSet {
    pub skeleton: Arc<Skeleton>,
    pub clips: Arc<Vec<AnimationClip>>,
    pub morphs: usize,
    index: BTreeMap<String, usize>,
    events: BTreeMap<String, Vec<ClipEvent>>,
    markers: BTreeMap<String, SyncTrack>,
    /// The joint whose travel is root motion, if root motion is on.
    pub root_joint: Option<usize>,
    /// Each clip's notify states (Phase 80a), by begin time.
    notify_states: BTreeMap<String, Vec<NotifyState>>,
    /// Each clip's float curves (Phase 80a), by name.
    curves: BTreeMap<String, Vec<FloatCurve>>,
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
            markers: BTreeMap::new(),
            root_joint: None,
            notify_states: BTreeMap::new(),
            curves: BTreeMap::new(),
        }
    }

    /// Sets a clip's notify states (Phase 80a), sorted by when they begin; none takes them
    /// away. A window is cut off at the clip's end, so a clip held on its last frame closes
    /// it. States that are not windows ([`NotifyState::problem`]) are left out.
    pub fn set_notify_states(&mut self, clip: &str, mut states: Vec<NotifyState>) {
        let duration = self.clip(clip).map(|c| c.duration.max(0.0));
        states.retain(|s| s.problem().is_none());
        if let Some(duration) = duration {
            for state in &mut states {
                state.end = state.end.min(duration);
            }
        }
        states.sort_by(|a, b| a.begin.total_cmp(&b.begin).then(a.name.cmp(&b.name)));
        if states.is_empty() {
            self.notify_states.remove(clip);
        } else {
            self.notify_states.insert(clip.to_owned(), states);
        }
    }

    /// A clip's notify states.
    pub fn notify_states(&self, clip: &str) -> &[NotifyState] {
        self.notify_states.get(clip).map_or(&[], Vec::as_slice)
    }

    /// Sets a clip's float curves (Phase 80a), by name; none takes them away.
    pub fn set_curves(&mut self, clip: &str, mut curves: Vec<FloatCurve>) {
        curves.retain(|c| !c.name.is_empty() && !c.keys.is_empty());
        curves.sort_by(|a, b| a.name.cmp(&b.name));
        if curves.is_empty() {
            self.curves.remove(clip);
        } else {
            self.curves.insert(clip.to_owned(), curves);
        }
    }

    /// A clip's float curves.
    pub fn curves(&self, clip: &str) -> &[FloatCurve] {
        self.curves.get(clip).map_or(&[], Vec::as_slice)
    }

    /// A clip's events.
    pub fn clip_events(&self, clip: &str) -> &[ClipEvent] {
        self.events(clip)
    }

    /// Whether a clip has notify states or curves, which the evaluation follows tick by tick.
    fn authored(&self, clip: &str) -> bool {
        self.notify_states.contains_key(clip) || self.curves.contains_key(clip)
    }

    /// Sets a clip's events, sorted by time.
    pub fn set_events(&mut self, clip: &str, mut events: Vec<ClipEvent>) {
        events.sort_by(|a, b| a.time.total_cmp(&b.time));
        self.events.insert(clip.to_owned(), events);
    }

    /// Sets a clip's sync markers; none takes them away. Ignored for a clip the set has not
    /// got.
    pub fn set_markers(&mut self, clip: &str, markers: &[SyncMarker]) {
        let Some(duration) = self.clip(clip).map(|c| c.duration) else {
            return;
        };
        match SyncTrack::new(markers, duration) {
            Some(track) => {
                self.markers.insert(clip.to_owned(), track);
            }
            None => {
                self.markers.remove(clip);
            }
        }
    }

    /// A clip's sync markers, if it has any.
    pub fn markers(&self, clip: &str) -> Option<&SyncTrack> {
        self.markers.get(clip)
    }

    /// Finds `LeftFoot` and `RightFoot` markers (see [`foot_markers`]) for every clip that has
    /// no markers yet, in name order. Returns how many clips got some.
    pub fn detect_foot_markers(
        &mut self,
        left_foot: Option<usize>,
        right_foot: Option<usize>,
    ) -> usize {
        let found: Vec<(String, Vec<SyncMarker>)> = self
            .index
            .iter()
            .filter(|(name, _)| !self.markers.contains_key(*name))
            .map(|(name, &i)| {
                let markers = foot_markers(&self.skeleton, &self.clips[i], [left_foot, right_foot]);
                (name.clone(), markers)
            })
            .filter(|(_, markers)| !markers.is_empty())
            .collect();
        for (name, markers) in &found {
            self.set_markers(name, markers);
        }
        found.len()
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

/// A machine's books, and its inertialization if any of its transitions inertialize.
#[derive(Debug, Clone, PartialEq)]
struct MachineSlot {
    state: MachineState,
    seen: u64,
    inertia: Option<Box<Inertializer>>,
}

/// A sync group's phase.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GroupPhase {
    /// Last tick's phase and this tick's.
    previous: f32,
    phase: f32,
    seen: u64,
    /// The heaviest member this tick, which leads the next: its weight and node.
    leader: (f32, u32),
}

/// What a motion-matching node is playing.
#[derive(Debug, Clone, PartialEq)]
struct MatchSlot {
    /// Which database it searches, by address: a node handed another database (a chooser
    /// changed its mind) starts over in it.
    database: usize,
    /// An index into the database's clips.
    clip: usize,
    time: f32,
    since_search: f32,
    seen: u64,
    inertia: Inertializer,
}

/// What plays a clip, so its notify states are followed from one tick to the next: a clip
/// node, one clip of a blend space, a montage (by id) or a motion-matching node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ClipOwner {
    Clip(u32),
    BlendSpace(u32, u32),
    Montage(u32),
    MotionMatch(u32),
}

/// Which of a clip's notify states an owner has open.
#[derive(Debug, Clone, PartialEq)]
struct NotifySlot {
    clip: Arc<str>,
    open: Vec<bool>,
    seen: u64,
}

fn fresh_slot(clip: &Arc<str>, states: usize) -> NotifySlot {
    NotifySlot {
        clip: clip.clone(),
        open: vec![false; states],
        seen: 0,
    }
}

/// Fires the end of every state `slot` has open.
fn close_notifies(e: &mut Evaluation<'_>, slot: &NotifySlot) {
    let states = e.set.notify_states(&slot.clip);
    for (state, _) in states.iter().zip(&slot.open).filter(|(_, open)| **open) {
        e.events.push(FiredEvent {
            clip: slot.clip.clone(),
            name: notify_name(&state.name, NotifyPhase::End),
        });
    }
}

/// What the animation debugger (Phase 80e) is shown of one tick of a graph: every clip
/// sampled and how much of it shows, each state machine's state and blend, each
/// motion-matching node's choice with the candidates it weighed, the events and notifies
/// fired, and the curves' values. Recorded only with [`GraphState::record_debug`] on.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimDebug {
    pub clips: Vec<ClipDebug>,
    pub machines: Vec<MachineDebug>,
    pub matches: Vec<MatchDebug>,
    pub events: Vec<FiredEvent>,
    pub curves: BTreeMap<String, f32>,
}

/// A clip sampled on a tick.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipDebug {
    pub owner: ClipOwner,
    pub clip: Arc<str>,
    /// Seconds into the clip.
    pub time: f32,
    /// How much of the final pose the clip can reach.
    pub weight: f32,
}

/// A state machine on a tick.
#[derive(Debug, Clone, PartialEq)]
pub struct MachineDebug {
    pub node: u32,
    pub machine: Arc<str>,
    pub state: String,
    pub time_in_state: f32,
    /// The states shown, with their weights: one at 1 unless a transition is blending.
    pub weights: Vec<(String, f32)>,
}

/// A motion-matching node on a tick.
#[derive(Debug, Clone, PartialEq)]
pub struct MatchDebug {
    pub node: u32,
    /// The clip it plays after the tick, and where.
    pub clip: String,
    pub time: f32,
    /// Whether it searched this tick, and whether it switched to what it found.
    pub searched: bool,
    pub switched: bool,
    /// The best candidates of the search, cheapest first (empty on a tick it did not search).
    pub candidates: Vec<Candidate>,
    /// Each candidate's clip by name.
    pub candidate_clips: Vec<String>,
}

/// What a graph instance keeps between ticks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GraphState {
    playback: BTreeMap<u32, Playback>,
    machines: BTreeMap<u32, MachineSlot>,
    groups: BTreeMap<Arc<str>, GroupPhase>,
    matches: BTreeMap<u32, MatchSlot>,
    tick: u64,
    /// The montage playing in each slot (Phase 42d).
    montages: BTreeMap<Arc<str>, crate::montage::MontagePlay>,
    next_montage: u32,
    /// Montages that have ended since [`GraphState::take_montage_ends`] was last asked.
    montage_ends: Vec<crate::montage::MontageEnd>,
    /// The skeleton's full-body rig, found the first time a Full Body IK node runs (Phase 65b);
    /// `Some(None)` for a skeleton that is not a humanoid.
    full_body: Option<Option<Arc<FullBodyRig>>>,
    /// Each Spring node's chain, with its motion.
    springs: BTreeMap<u32, SpringSlot>,
    /// Whether rig nodes write down what they did (Phase 65c's debugger).
    pub record_rig: bool,
    rig_steps: Vec<RigStep>,
    /// The notify states each clip's player has open (Phase 80a).
    notifies: BTreeMap<ClipOwner, NotifySlot>,
    /// Whether each tick is written down for the animation debugger (Phase 80e).
    pub record_debug: bool,
    debug: AnimDebug,
    /// Each distance-matched clip's root travel, measured once (Phase 80f).
    travel: BTreeMap<Arc<str>, Arc<crate::extras::TravelCurve>>,
}

#[derive(Debug, Clone, PartialEq)]
struct SpringSlot {
    chain: SpringChain,
    seen: u64,
}

/// What one tick produced besides the pose.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TickOutput {
    pub root_motion: RootMotion,
    pub events: Vec<FiredEvent>,
    /// The clips' float curves (Phase 80a): each the mean of the clips carrying it, weighted
    /// by how much of each the pose shows. Empty for clips without curves.
    pub curves: BTreeMap<String, f32>,
}

struct Evaluation<'a> {
    arena: &'a PoseArena,
    set: &'a ClipSet,
    machines: &'a BTreeMap<String, StateMachineDef>,
    delta: f32,
    /// Where the character is, for springs that swing in world space.
    world: Mat4,
    rest: Pose,
    events: Vec<FiredEvent>,
    /// Each curve's weighted sum and its weights.
    curves: BTreeMap<String, (f32, f32)>,
    debug: Option<AnimDebug>,
}

impl GraphState {
    /// Evaluates the arena's output for a tick of `delta` seconds, with the character at the
    /// origin.
    pub fn evaluate(
        &mut self,
        arena: &PoseArena,
        set: &ClipSet,
        machines: &BTreeMap<String, StateMachineDef>,
        delta: f32,
    ) -> (Pose, TickOutput) {
        self.evaluate_in(arena, set, machines, delta, Mat4::IDENTITY)
    }

    /// As [`GraphState::evaluate`], with the character placed by `world`: Spring nodes swing
    /// in world space, so a character that walks or turns swings its straps.
    pub fn evaluate_in(
        &mut self,
        arena: &PoseArena,
        set: &ClipSet,
        machines: &BTreeMap<String, StateMachineDef>,
        delta: f32,
        world: Mat4,
    ) -> (Pose, TickOutput) {
        self.tick += 1;
        self.rig_steps.clear();
        let mut evaluation = Evaluation {
            arena,
            set,
            machines,
            delta: delta.max(0.0),
            world,
            rest: Pose::rest(&set.skeleton, set.morphs),
            events: Vec::new(),
            curves: BTreeMap::new(),
            debug: self.record_debug.then(AnimDebug::default),
        };
        let (pose, root_motion) = self.pose(&mut evaluation, arena.output, 1.0, 0);
        // What was not reached this tick is forgotten, so it starts over when it returns
        // and the maps do not grow with every node a graph ever visited.
        let tick = self.tick;
        self.playback.retain(|_, playback| playback.seen == tick);
        self.machines.retain(|_, slot| slot.seen == tick);
        self.groups.retain(|_, group| group.seen == tick);
        self.matches.retain(|_, slot| slot.seen == tick);
        self.springs.retain(|_, slot| slot.seen == tick);
        // A notify state whose player was not reached ends: the machine left its state, the
        // montage was interrupted.
        if !self.notifies.is_empty() {
            let gone: Vec<ClipOwner> = self
                .notifies
                .iter()
                .filter(|(_, slot)| slot.seen != tick)
                .map(|(owner, _)| *owner)
                .collect();
            for owner in gone {
                if let Some(slot) = self.notifies.remove(&owner) {
                    close_notifies(&mut evaluation, &slot);
                }
            }
        }
        let curves: BTreeMap<String, f32> = std::mem::take(&mut evaluation.curves)
            .into_iter()
            .filter(|(_, (_, weight))| *weight > 0.0)
            .map(|(name, (sum, weight))| (name, sum / weight))
            .collect();
        if let Some(mut debug) = evaluation.debug.take() {
            debug.events = evaluation.events.clone();
            debug.curves = curves.clone();
            self.debug = debug;
        }
        (
            pose,
            TickOutput {
                root_motion,
                events: evaluation.events,
                curves,
            },
        )
    }

    /// What the last tick looked like to the animation debugger (Phase 80e); empty unless
    /// [`GraphState::record_debug`] was on for it.
    pub fn debug(&self) -> &AnimDebug {
        &self.debug
    }

    /// Follows a clip played from `from` to `to` by `owner` this tick: its notify states
    /// begin, tick and end, its curves are added in by `weight`, and the debugger is told.
    #[allow(clippy::too_many_arguments)]
    fn played(
        &mut self,
        e: &mut Evaluation<'_>,
        owner: ClipOwner,
        clip: &Arc<str>,
        from: f32,
        to: f32,
        wrapped: bool,
        weight: f32,
    ) {
        if let Some(debug) = &mut e.debug {
            debug.clips.push(ClipDebug {
                owner,
                clip: clip.clone(),
                time: to,
                weight,
            });
        }
        if !e.set.authored(clip) && !self.notifies.contains_key(&owner) {
            return;
        }
        let set = e.set;
        if weight > 0.0 {
            for curve in set.curves(clip) {
                let entry = e.curves.entry(curve.name.clone()).or_insert((0.0, 0.0));
                entry.0 += weight * curve.keys.evaluate(to);
                entry.1 += weight;
            }
        }
        let states = set.notify_states(clip);
        let tick = self.tick;
        let mut slot = match self.notifies.remove(&owner) {
            Some(slot) if slot.clip == *clip => slot,
            Some(other) => {
                // The owner plays another clip now (motion matching switched): what the
                // last one had open ends first.
                close_notifies(e, &other);
                fresh_slot(clip, states.len())
            }
            None => fresh_slot(clip, states.len()),
        };
        slot.seen = tick;
        if states.is_empty() {
            return;
        }
        slot.open.resize(states.len(), false);
        let events = &mut e.events;
        crate::notify::step(
            states,
            &mut slot.open,
            from,
            to,
            wrapped,
            weight > 0.0,
            |index, phase| {
                events.push(FiredEvent {
                    clip: clip.clone(),
                    name: notify_name(&states[index].name, phase),
                });
            },
        );
        if slot.open.iter().any(|&open| open) {
            self.notifies.insert(owner, slot);
        }
    }

    /// What each rig node did on the last tick, in the order they ran; empty unless
    /// [`GraphState::record_rig`] is set.
    pub fn rig_steps(&self) -> &[RigStep] {
        &self.rig_steps
    }

    /// The joints' model-space positions, when rig nodes are being recorded.
    fn before(&self, skeleton: &Skeleton, pose: &Pose) -> Option<Vec<Vec3>> {
        self.record_rig
            .then(|| ModelPose::new(skeleton, &pose.joints).positions)
    }

    /// The full-body rig of the skeleton, found once.
    fn full_body(&mut self, skeleton: &Skeleton) -> Option<Arc<FullBodyRig>> {
        self.full_body
            .get_or_insert_with(|| FullBodyRig::detect(skeleton).map(Arc::new))
            .clone()
    }

    /// Writes down a rig node's work for the debugger.
    fn record(
        &mut self,
        skeleton: &Skeleton,
        step: RigStep,
        before: Option<Vec<Vec3>>,
        after: &Pose,
    ) {
        let Some(before) = before else {
            return;
        };
        self.rig_steps.push(RigStep {
            before,
            after: ModelPose::new(skeleton, &after.joints).positions,
            ..step
        });
    }

    /// Plays `montage` into the slot `slot`, from `section` (its start if `None` or unknown),
    /// returning its id. A montage already playing there is interrupted.
    pub fn play_montage(&mut self, slot: &str, montage: Montage, section: Option<&str>) -> u32 {
        self.next_montage += 1;
        let id = self.next_montage;
        let start = section
            .and_then(|s| montage.section(s))
            .unwrap_or(0.0)
            .max(0.0);
        let play = crate::montage::MontagePlay {
            id,
            montage,
            time: start,
            elapsed: 0.0,
            stopping: None,
            weight: 0.0,
        };
        if let Some(old) = self.montages.insert(Arc::from(slot), play) {
            self.montage_ends.push(MontageEnd {
                id: old.id,
                slot: Arc::from(slot),
                result: MontageResult::Interrupted,
            });
        }
        id
    }

    /// Jumps the montage in `slot` to one of its sections. Whether it could.
    pub fn jump_montage(&mut self, slot: &str, section: &str) -> bool {
        let Some(play) = self.montages.get_mut(slot) else {
            return false;
        };
        match play.montage.section(section) {
            Some(time) => {
                play.time = time.max(0.0);
                true
            }
            None => false,
        }
    }

    /// Eases the montage in `slot` out over `seconds` (at once for 0), ending it as stopped.
    /// Whether one was playing.
    pub fn stop_montage(&mut self, slot: &str, seconds: f32) -> bool {
        let Some(play) = self.montages.get_mut(slot) else {
            return false;
        };
        if play.stopping.is_none() {
            play.stopping = Some((play.elapsed, seconds.max(0.0), play.weight));
        }
        true
    }

    /// The montage in a slot: its id, seconds into its clip, and the weight it was drawn at.
    pub fn montage(&self, slot: &str) -> Option<(u32, f32, f32)> {
        self.montages
            .get(slot)
            .map(|play| (play.id, play.time, play.weight))
    }

    /// Whether the montage `id` is playing in any slot.
    pub fn montage_playing(&self, id: u32) -> bool {
        self.montages.values().any(|play| play.id == id)
    }

    /// The montages that ended since this was last asked, in the order they ended.
    pub fn take_montage_ends(&mut self) -> Vec<MontageEnd> {
        std::mem::take(&mut self.montage_ends)
    }

    /// The state a machine node is in, for the debugger and the tests.
    pub fn machine(&self, node: u32) -> Option<&MachineState> {
        self.machines.get(&node).map(|slot| &slot.state)
    }

    /// Where a clip node is (seconds) or a blend space (its phase), as of the last tick.
    pub fn clip_time(&self, node: u32) -> Option<f32> {
        self.playback.get(&node).map(|playback| playback.time)
    }

    /// A sync group's phase as of the last tick, for the debugger and the tests.
    pub fn sync_phase(&self, group: &str) -> Option<f32> {
        self.groups.get(group).map(|g| g.phase)
    }

    /// The clip (an index into the database's clips) and time a motion-matching node is
    /// playing, and whether it is inertializing.
    pub fn motion_match(&self, node: u32) -> Option<(usize, f32, bool)> {
        self.matches
            .get(&node)
            .map(|slot| (slot.clip, slot.time, slot.inertia.active()))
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
                sync_group,
            } => {
                let set = e.set;
                let Some(source) = set.clip(&clip) else {
                    return (e.rest.clone(), RootMotion::default());
                };
                let duration = source.duration.max(0.0);
                let (from, to) = match &sync_group {
                    None => {
                        let from = self.playback_time(node, start.clamp(0.0, duration));
                        (from, advance(from, e.delta * speed, duration, looping))
                    }
                    Some(group) => {
                        let (a, b) = self.sync(e, group, node, handle, weight);
                        let track = looping.then(|| set.markers(&clip)).flatten();
                        (
                            clip_time(track, a, duration, looping),
                            clip_time(track, b, duration, looping),
                        )
                    }
                };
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
                let wrapped = looping && speed > 0.0 && to < from;
                self.played(e, ClipOwner::Clip(node), &clip, from, to, wrapped, weight);
                let mut pose = Pose::sample(&set.skeleton, set.morphs, source, to);
                let motion = root_motion(set, source, &mut pose, from, to, looping);
                (pose, motion)
            }
            PoseExpr::BlendSpace {
                node,
                clips,
                weights,
                speed,
                sync_group,
            } => {
                // One phase for every sample: each clip plays at the rate that keeps it in
                // step with the others, so the feet agree whatever the weights.
                let set = e.set;
                let tracks = synced_tracks(set, &clips, &weights);
                let (from, to) = match &sync_group {
                    None => {
                        let from = self.playback_time(node, 0.0);
                        let to = blend_advance(set, &clips, &weights, speed, from, e.delta);
                        (from, to)
                    }
                    Some(group) => self.sync(e, group, node, handle, weight),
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
                for (index, (clip, &w)) in clips.iter().zip(&weights).enumerate() {
                    let Some(source) = set.clip(clip).filter(|_| w > 0.0) else {
                        continue;
                    };
                    let duration = source.duration.max(0.0);
                    let track = tracks
                        .as_ref()
                        .and_then(|t| t.get(index).copied().flatten());
                    let (t0, t1) = match track {
                        Some(track) => (track.time_at(from), track.time_at(to)),
                        None => (from * duration, to * duration),
                    };
                    if weight * w > 0.0 {
                        fire(e, clip, t0, t1, duration, speed > 0.0);
                    }
                    let owner = ClipOwner::BlendSpace(node, index as u32);
                    let wrapped = speed > 0.0 && t1 < t0;
                    self.played(e, owner, clip, t0, t1, wrapped, weight * w);
                    let mut pose = Pose::sample(&set.skeleton, set.morphs, source, t1);
                    let motion = root_motion(set, source, &mut pose, t0, t1, true);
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
            PoseExpr::Slot {
                source,
                name,
                mask_root,
            } => {
                // What is under the slot runs whatever plays over it: a montage on the upper
                // body leaves the legs' machine exactly where it would have been.
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let set = e.set;
                let Some(play) = self.montages.get_mut(&name) else {
                    return (pose, motion);
                };
                let Some(clip) = set.clip(&play.montage.clip) else {
                    let id = play.id;
                    self.montages.remove(&name);
                    self.montage_ends.push(MontageEnd {
                        id,
                        slot: name,
                        result: MontageResult::Completed,
                    });
                    return (pose, motion);
                };
                let duration = clip.duration.max(0.0);
                let from = play.time;
                let to = (from + e.delta * play.montage.speed.max(0.0)).min(duration);
                play.time = to;
                play.elapsed += e.delta;
                let blend = play.weight_at(duration);
                play.weight = blend;
                let clip_name: Arc<str> = Arc::from(play.montage.clip.as_str());
                if blend * weight > 0.0 {
                    fire(e, &clip_name, from, to, duration, false);
                }
                let owner = ClipOwner::Montage(play.id);
                let over = Pose::sample(&set.skeleton, set.morphs, clip, to);
                let mask = match set.skeleton.joint_index(&mask_root) {
                    Some(root) => JointMask::subtree(&set.skeleton, root),
                    None => JointMask::all(set.skeleton.joints.len()),
                };
                pose.blend_masked(&over, blend, &mask);
                let stopped = play.stopping.is_some() && blend <= 0.0;
                let ended = to >= duration || stopped;
                if ended {
                    let id = play.id;
                    self.montages.remove(&name);
                    self.montage_ends.push(MontageEnd {
                        id,
                        slot: name,
                        result: match stopped {
                            true => MontageResult::Stopped,
                            false => MontageResult::Completed,
                        },
                    });
                }
                self.played(e, owner, &clip_name, from, to, false, blend * weight);
                (pose, motion)
            }
            PoseExpr::AimOffset {
                node: _,
                base,
                clips,
                positions,
                point,
                reference,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, base, weight, depth + 1);
                let set = e.set;
                let weights = weights_2d(&positions, point);
                let mut blended: Option<Pose> = None;
                let mut total = 0.0;
                for (clip, &w) in clips.iter().zip(&weights) {
                    let Some(source) = set.clip(clip).filter(|_| w > 0.0) else {
                        continue;
                    };
                    let sample = Pose::sample(&set.skeleton, set.morphs, source, 0.0);
                    total += w;
                    match &mut blended {
                        None => blended = Some(sample),
                        Some(b) => b.blend(&sample, w / total),
                    }
                }
                let centre = set.clip(&reference).map_or_else(
                    || e.rest.clone(),
                    |c| Pose::sample(&set.skeleton, set.morphs, c, 0.0),
                );
                if let Some(over) = blended {
                    pose.add(&over, &centre, share.clamp(0.0, 1.0));
                }
                (pose, motion)
            }
            PoseExpr::DistanceMatch {
                node,
                clip,
                distance,
                start,
            } => {
                let set = e.set;
                let Some(source) = set.clip(&clip) else {
                    return (e.rest.clone(), RootMotion::default());
                };
                let root = set.root_joint.unwrap_or(0);
                let curve = self
                    .travel
                    .entry(clip.clone())
                    .or_insert_with(|| {
                        Arc::new(crate::extras::TravelCurve::of(
                            &set.skeleton,
                            source,
                            root,
                            60.0,
                        ))
                    })
                    .clone();
                let wanted = match start {
                    true => curve.time_at_distance(distance),
                    false => curve.time_with_remaining(distance),
                };
                let from = self.playback_time(node, wanted);
                let to = wanted.max(from).min(source.duration.max(0.0));
                self.playback.insert(
                    node,
                    Playback {
                        time: to,
                        seen: self.tick,
                    },
                );
                if weight > 0.0 {
                    fire(e, &clip, from, to, source.duration.max(0.0), false);
                }
                self.played(e, ClipOwner::Clip(node), &clip, from, to, false, weight);
                let mut pose = Pose::sample(&set.skeleton, set.morphs, source, to);
                // The travel stays out of the pose and is not handed on: gameplay moves the
                // character, and the clip follows how far it has to go.
                let _ = root_motion_at(&set.skeleton, root, source, &mut pose, to, to, false);
                (pose, RootMotion::default())
            }
            PoseExpr::OrientationWarp {
                node,
                source,
                angle,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let Some(rig) = self.full_body(skeleton) else {
                    return (pose, motion);
                };
                crate::extras::orientation_warp(
                    skeleton,
                    &mut pose.joints,
                    rig.hips,
                    &rig.torso,
                    angle,
                    share.clamp(0.0, 1.0),
                );
                let step = RigStep {
                    node,
                    kind: "Orientation Warp",
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
                (pose, motion)
            }
            PoseExpr::SlopeWarp {
                node,
                source,
                normal,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let Some(rig) = self.full_body(skeleton) else {
                    return (pose, motion);
                };
                let legs: Vec<crate::ik::TwoBoneChain> = rig
                    .legs
                    .iter()
                    .flatten()
                    .map(|leg| crate::ik::TwoBoneChain {
                        root: leg.upper,
                        mid: leg.lower,
                        end: leg.end,
                    })
                    .collect();
                crate::extras::slope_warp(
                    skeleton,
                    &mut pose.joints,
                    rig.hips,
                    &legs,
                    normal,
                    share.clamp(0.0, 1.0),
                );
                let step = RigStep {
                    node,
                    kind: "Slope Warp",
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
                (pose, motion)
            }
            PoseExpr::FullBodyIk {
                node,
                source,
                effectors,
                pin_feet,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let Some(rig) = self.full_body(skeleton) else {
                    return (pose, motion);
                };
                let mut goals = BTreeMap::new();
                for &(effector, position, share) in &effectors {
                    if share > 0.0 {
                        let goal = Goal {
                            position,
                            rotation: None,
                            weight: share,
                        };
                        goals.insert(effector, EffectorGoal::Target(goal));
                    }
                }
                if pin_feet {
                    for foot in [Effector::LeftFoot, Effector::RightFoot] {
                        goals
                            .entry(foot)
                            .or_insert(EffectorGoal::Pin { weight: 1.0 });
                    }
                }
                rig.solve(skeleton, &mut pose.joints, &goals);
                let model = before
                    .is_some()
                    .then(|| ModelPose::new(skeleton, &pose.joints).positions);
                let reached = effectors
                    .iter()
                    .filter(|(_, _, share)| *share > 0.0)
                    .filter_map(|&(effector, target, _)| {
                        let joint = rig.joint(effector)?;
                        Some((model.as_ref()?[joint], target))
                    })
                    .collect();
                let step = RigStep {
                    node,
                    kind: "Full Body IK",
                    effectors: reached,
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
                (pose, motion)
            }
            PoseExpr::SplineIk {
                node,
                source,
                root,
                tip,
                target,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let chain = skeleton
                    .joint_index(&root)
                    .zip(skeleton.joint_index(&tip))
                    .and_then(|(root, tip)| chain_between(skeleton, root, tip));
                let Some(chain) = chain else {
                    return (pose, motion);
                };
                spline_ik(
                    skeleton,
                    &mut pose.joints,
                    &chain,
                    target,
                    share.clamp(0.0, 1.0),
                );
                let tip_at =
                    ModelPose::new(skeleton, &pose.joints).positions[chain[chain.len() - 1]];
                let step = RigStep {
                    node,
                    kind: "Spline IK",
                    effectors: vec![(tip_at, target)],
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
                (pose, motion)
            }
            PoseExpr::Aim {
                node,
                source,
                joint,
                axis,
                target,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let Some(joint) = skeleton.joint_index(&joint) else {
                    return (pose, motion);
                };
                aim(
                    skeleton,
                    &mut pose.joints,
                    joint,
                    axis,
                    target,
                    share.clamp(0.0, 1.0),
                );
                let at = ModelPose::new(skeleton, &pose.joints).positions[joint];
                let step = RigStep {
                    node,
                    kind: "Aim",
                    lines: vec![(at, target)],
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
                (pose, motion)
            }
            PoseExpr::Constraint {
                node,
                source,
                kind,
                joint,
                target,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let (Some(joint), Some(target)) =
                    (skeleton.joint_index(&joint), skeleton.joint_index(&target))
                else {
                    return (pose, motion);
                };
                constrain(skeleton, &mut pose.joints, kind, joint, target, share);
                let at = ModelPose::new(skeleton, &pose.joints).positions;
                let step = RigStep {
                    node,
                    kind: "Constraint",
                    lines: vec![(at[joint], at[target])],
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
                (pose, motion)
            }
            PoseExpr::Spring {
                node,
                source,
                root,
                tip,
                stiffness,
                damping,
                gravity,
                weight: share,
            } => {
                let (mut pose, motion) = self.pose(e, source, weight, depth + 1);
                let skeleton = &e.set.skeleton;
                let before = self.before(skeleton, &pose);
                let chain = skeleton
                    .joint_index(&root)
                    .zip(skeleton.joint_index(&tip))
                    .and_then(|(root, tip)| chain_between(skeleton, root, tip));
                let Some(chain) = chain else {
                    return (pose, motion);
                };
                let gravity = Vec3::new(0.0, -gravity, 0.0);
                let tick = self.tick;
                let slot = self
                    .springs
                    .remove(&node)
                    .filter(|slot| slot.seen + 1 == tick && slot.chain.joints == chain)
                    .unwrap_or_else(|| SpringSlot {
                        chain: SpringChain::new(chain.clone(), stiffness, damping, gravity),
                        seen: tick,
                    });
                let mut chain = slot.chain;
                chain.stiffness = stiffness;
                chain.damping = damping;
                chain.gravity = gravity;
                let animated = pose.clone();
                chain.step(skeleton, &mut pose.joints, e.world, e.delta);
                let share = share.clamp(0.0, 1.0);
                if share < 1.0 {
                    let swung = std::mem::replace(&mut pose, animated);
                    pose.blend(&swung, share);
                }
                self.springs.insert(node, SpringSlot { chain, seen: tick });
                let step = RigStep {
                    node,
                    kind: "Spring",
                    ..Default::default()
                };
                self.record(skeleton, step, before, &pose);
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
                    .remove(&node)
                    .filter(|slot| slot.seen + 1 == self.tick);
                let (state, inertia) = match resumed {
                    Some(slot) => (Some(slot.state), slot.inertia),
                    None => (None, None),
                };
                let mut state = state.unwrap_or_else(|| MachineState::enter(def));
                let mut inertia = def.inertializes().then(|| inertia.unwrap_or_default());
                // Whether the current state has played out, as far as last tick knew.
                let remaining = states
                    .get(state.current)
                    .map_or(f32::INFINITY, |&h| self.remaining(e, h, 0));
                state.step(def, &conditions, remaining, e.delta);
                self.machines.insert(
                    node,
                    MachineSlot {
                        state: state.clone(),
                        seen: self.tick,
                        inertia: None,
                    },
                );

                let blending = state.blending();
                let leaving = state.leaving().cloned();
                let shown = leaving.as_ref().map_or(&blending, |(b, _)| b);
                // Every state the tick needs, each sampled once: what is shown, and on the
                // tick an inertialization fires, the state it goes to, which plays in full.
                let mut needed = shown.weights();
                if leaving.is_some() {
                    match needed.iter_mut().find(|(s, _)| *s == state.current) {
                        Some((_, w)) => *w += 1.0,
                        None => needed.push((state.current, 1.0)),
                    }
                }
                let mut poses: Vec<(usize, (Pose, RootMotion))> = Vec::with_capacity(needed.len());
                for (index, share) in needed {
                    let handle = states.get(index).copied().unwrap_or(REST);
                    let pose = self.pose(e, handle, weight * share, depth + 1);
                    poses.push((index, pose));
                }
                let output = match inertia.as_deref_mut() {
                    None => fold(shown, &poses),
                    Some(inertia) => {
                        // On the tick an inertialization fires, what was shown carries on
                        // being shown; the new state takes over from the next.
                        let output = inertia.output(fold(shown, &poses), e.delta);
                        if let Some((_, duration)) = leaving {
                            let target = fold(&blending, &poses);
                            inertia.start(&output, target, duration, e.delta);
                        }
                        inertia.shown(&output);
                        output
                    }
                };
                if let Some(slot) = self.machines.get_mut(&node) {
                    slot.inertia = inertia;
                }
                if let Some(debug) = &mut e.debug {
                    let name = |index: usize| def.states.get(index).cloned().unwrap_or_default();
                    debug.machines.push(MachineDebug {
                        node,
                        machine: machine.clone(),
                        state: name(state.current),
                        time_in_state: state.time_in_state,
                        weights: shown
                            .weights()
                            .into_iter()
                            .map(|(index, w)| (name(index), w))
                            .collect(),
                    });
                }
                output
            }
            PoseExpr::MotionMatch {
                node,
                database,
                velocity,
                facing,
                interval,
                bias,
                blend,
            } => self.motion_match_pose(
                e, node, &database, velocity, facing, interval, bias, blend, weight,
            ),
        }
    }

    /// The phases a member of a sync group plays from and to this tick.
    ///
    /// The first member reached in a tick advances the group, by the rule of last tick's
    /// leader if it is in this tick's arena (and by its own otherwise, which is also how a
    /// group starts: from where its first member is). Later members take the phase as it
    /// is. Every member offers its weight for leading the next tick; the heaviest wins, the
    /// first reached among equals.
    fn sync(
        &mut self,
        e: &Evaluation<'_>,
        group: &Arc<str>,
        node: u32,
        handle: PoseHandle,
        weight: f32,
    ) -> (f32, f32) {
        let tick = self.tick;
        if let Some(g) = self.groups.get_mut(group)
            && g.seen == tick
        {
            if weight > g.leader.0 {
                g.leader = (weight, node);
            }
            return (g.previous, g.phase);
        }
        let (from, lead) = match self.groups.get(group).filter(|g| g.seen + 1 == tick) {
            Some(g) => (g.phase, e.arena.member(group, g.leader.1).unwrap_or(handle)),
            None => (self.own_phase(e, handle), handle),
        };
        let to = self.advance_phase(e, lead, from);
        self.groups.insert(
            group.clone(),
            GroupPhase {
                previous: from,
                phase: to,
                seen: tick,
                leader: (weight, node),
            },
        );
        (from, to)
    }

    /// Where a clip or blend space is in its cycle on its own: its phase if it played last
    /// tick, its start if not.
    fn own_phase(&self, e: &Evaluation<'_>, handle: PoseHandle) -> f32 {
        match e.arena.get(handle) {
            PoseExpr::Clip {
                node,
                clip,
                looping,
                start,
                ..
            } => {
                let Some(source) = e.set.clip(clip) else {
                    return 0.0;
                };
                let duration = source.duration.max(0.0);
                let time = self.playback_time(*node, start.clamp(0.0, duration));
                let track = looping.then(|| e.set.markers(clip)).flatten();
                clip_phase(track, time, duration, *looping)
            }
            PoseExpr::BlendSpace { node, .. } => self.playback_time(*node, 0.0),
            _ => 0.0,
        }
    }

    /// A clip or blend space's phase `phase` moved on by a tick at its own rate.
    fn advance_phase(&self, e: &Evaluation<'_>, handle: PoseHandle, phase: f32) -> f32 {
        match e.arena.get(handle) {
            PoseExpr::Clip {
                clip,
                speed,
                looping,
                ..
            } => {
                let Some(source) = e.set.clip(clip) else {
                    return phase;
                };
                let duration = source.duration.max(0.0);
                if duration <= 0.0 {
                    return phase;
                }
                let track = looping.then(|| e.set.markers(clip)).flatten();
                let time = clip_time(track, phase, duration, *looping);
                let next = advance(time, e.delta * speed, duration, *looping);
                clip_phase(track, next, duration, *looping)
            }
            PoseExpr::BlendSpace {
                clips,
                weights,
                speed,
                ..
            } => blend_advance(e.set, clips, weights, *speed, phase, e.delta),
            _ => phase,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn motion_match_pose(
        &mut self,
        e: &mut Evaluation<'_>,
        node: u32,
        db: &MotionDatabase,
        velocity: [f32; 2],
        facing: [f32; 2],
        interval: f32,
        bias: f32,
        blend: f32,
        weight: f32,
    ) -> (Pose, RootMotion) {
        if db.is_empty() {
            return (e.rest.clone(), RootMotion::default());
        }
        let tick = self.tick;
        let delta = e.delta;
        let address = std::ptr::from_ref(db) as usize;
        let resumed = self
            .matches
            .remove(&node)
            .filter(|slot| slot.seen + 1 == tick && slot.database == address);
        let fresh = resumed.is_none();
        let mut slot = resumed.unwrap_or(MatchSlot {
            database: address,
            clip: 0,
            time: 0.0,
            since_search: 0.0,
            seen: tick,
            inertia: Inertializer::default(),
        });
        let set = e.set;
        let length = |clip: usize| {
            db.clips
                .get(clip)
                .and_then(|c| set.clip(&c.name))
                .map_or((0.0, false), |source| {
                    (source.duration.max(0.0), db.clips[clip].looping)
                })
        };

        // Where the clip playing has got to.
        let from = slot.time;
        let (duration, looping) = length(slot.clip);
        let to = if fresh {
            from
        } else {
            advance(from, delta, duration, looping)
        };
        let ended = !fresh && !looping && to >= duration;
        if !fresh {
            slot.since_search += delta;
        }

        // A search, now and then, and a switch if it found something clearly better.
        let mut switch = None;
        let mut searched = false;
        let mut candidates = Vec::new();
        if fresh || ended || slot.since_search >= interval {
            searched = true;
            slot.since_search = 0.0;
            let current = if fresh {
                None
            } else {
                db.frame_near(slot.clip, to)
            };
            let moving = current.map_or([0.0, 0.0], |f| db.root_velocity[f]);
            let trajectory = db.desired_trajectory(moving, velocity, facing, MATCH_HALFLIFE);
            let query = db.query(current, &trajectory);
            if e.debug.is_some() {
                candidates = db.candidates(&query, 8, |_| true);
            }
            if let Some((best, cost)) = db.search(&query) {
                let keep = current.is_some_and(|current| {
                    let same_clip = db.frames[best].clip == db.frames[current].clip;
                    let close = (best as f32 - current as f32).abs() <= db.rate * 0.2;
                    !ended && ((same_clip && close) || db.cost(&query, current) <= cost + bias)
                });
                if !keep {
                    switch = Some(best);
                }
            }
        }

        let output = match switch {
            Some(best) if fresh => {
                let frame = db.frames[best];
                slot.clip = frame.clip as usize;
                slot.time = frame.time;
                let first = self.match_sample(e, node, db, slot.clip, frame.time, frame.time, 0.0);
                slot.inertia.output(first, delta)
            }
            Some(best) => {
                let riding = self.match_sample(e, node, db, slot.clip, from, to, weight);
                let shown = slot.inertia.output(riding, delta);
                let frame = db.frames[best];
                slot.clip = frame.clip as usize;
                slot.time = frame.time;
                let (duration, looping) = length(slot.clip);
                let before = advance(frame.time, -delta, duration, looping);
                let target = self.match_sample(e, node, db, slot.clip, before, frame.time, 0.0);
                slot.inertia.start(&shown, target, blend, delta);
                shown
            }
            None => {
                slot.time = to;
                let riding = self.match_sample(e, node, db, slot.clip, from, to, weight);
                slot.inertia.output(riding, delta)
            }
        };
        slot.inertia.shown(&output);
        slot.seen = tick;
        if let Some(debug) = &mut e.debug {
            debug.matches.push(MatchDebug {
                node,
                clip: db
                    .clips
                    .get(slot.clip)
                    .map(|c| c.name.clone())
                    .unwrap_or_default(),
                time: slot.time,
                searched,
                switched: switch.is_some(),
                candidate_clips: candidates
                    .iter()
                    .map(|c| {
                        db.clips
                            .get(c.clip as usize)
                            .map(|clip| clip.name.clone())
                            .unwrap_or_default()
                    })
                    .collect(),
                candidates,
            });
        }
        self.matches.insert(node, slot);
        output
    }

    /// A database clip from `from` to `to`, its root's travel taken out of the pose (and
    /// handed on as root motion if root motion is on), firing its events if `weight` says
    /// it is seen.
    #[allow(clippy::too_many_arguments)]
    fn match_sample(
        &mut self,
        e: &mut Evaluation<'_>,
        node: u32,
        db: &MotionDatabase,
        clip: usize,
        from: f32,
        to: f32,
        weight: f32,
    ) -> (Pose, RootMotion) {
        let set = e.set;
        let Some((entry, source)) = db
            .clips
            .get(clip)
            .and_then(|entry| set.clip(&entry.name).map(|source| (entry, source)))
        else {
            return (e.rest.clone(), RootMotion::default());
        };
        let duration = source.duration.max(0.0);
        if weight > 0.0 && !set.events(&entry.name).is_empty() {
            let name: Arc<str> = Arc::from(entry.name.as_str());
            fire(e, &name, from, to, duration, entry.looping);
        }
        // A sample taken only to inertialize towards is not played: its notifies wait for
        // the tick that plays it.
        if weight > 0.0 && (e.debug.is_some() || set.authored(&entry.name)) {
            let name: Arc<str> = Arc::from(entry.name.as_str());
            let wrapped = entry.looping && to < from;
            self.played(
                e,
                ClipOwner::MotionMatch(node),
                &name,
                from,
                to,
                wrapped,
                weight,
            );
        }
        let mut pose = Pose::sample(&set.skeleton, set.morphs, source, to);
        let motion = root_motion_at(
            &set.skeleton,
            db.joints.root,
            source,
            &mut pose,
            from,
            to,
            entry.looping,
        );
        let motion = if set.root_joint.is_some() {
            motion
        } else {
            RootMotion::default()
        };
        (pose, motion)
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
            PoseExpr::Layer { base, .. }
            | PoseExpr::Additive { base, .. }
            | PoseExpr::AimOffset { base, .. } => self.remaining(e, *base, depth + 1),
            PoseExpr::DistanceMatch { node, clip, .. } => {
                let duration = e.set.clip(clip).map_or(0.0, |c| c.duration);
                (duration - self.playback_time(*node, 0.0)).max(0.0)
            }
            PoseExpr::Slot { source, .. }
            | PoseExpr::OrientationWarp { source, .. }
            | PoseExpr::SlopeWarp { source, .. }
            | PoseExpr::FullBodyIk { source, .. }
            | PoseExpr::SplineIk { source, .. }
            | PoseExpr::Aim { source, .. }
            | PoseExpr::Constraint { source, .. }
            | PoseExpr::Spring { source, .. } => self.remaining(e, *source, depth + 1),
            PoseExpr::StateMachine { node, states, .. } => self
                .machines
                .get(node)
                .and_then(|slot| states.get(slot.state.current))
                .map_or(f32::INFINITY, |&h| self.remaining(e, h, depth + 1)),
            _ => f32::INFINITY,
        }
    }
}

/// A machine's blend from the states' poses, sampled once each: the base, and each layer
/// blended over it in turn.
fn fold(blending: &Blending, poses: &[(usize, (Pose, RootMotion))]) -> (Pose, RootMotion) {
    let get = |state: usize| {
        poses
            .iter()
            .find(|(s, _)| *s == state)
            .map(|(_, pose)| pose)
    };
    let Some(base) = get(blending.base) else {
        return (Pose::default(), RootMotion::default());
    };
    let (mut pose, mut motion) = base.clone();
    for (state, alpha) in &blending.layers {
        if let Some((to, to_motion)) = get(*state) {
            pose.blend(to, *alpha);
            motion.blend(to_motion, *alpha);
        }
    }
    (pose, motion)
}

/// The tracks of a blend space's clips, if every clip it is playing has markers and they are
/// the same markers: one per clip, `None` for a clip it is not playing.
fn synced_tracks<'a>(
    set: &'a ClipSet,
    clips: &[Arc<str>],
    weights: &[f32],
) -> Option<Vec<Option<&'a SyncTrack>>> {
    let mut names: Option<&[String]> = None;
    let mut out = Vec::with_capacity(clips.len());
    for (clip, &w) in clips.iter().zip(weights) {
        if w > 0.0 && set.clip(clip).is_some() {
            let track = set.markers(clip)?;
            match names {
                None => names = Some(track.names()),
                Some(names) if names == track.names() => {}
                Some(_) => return None,
            }
            out.push(Some(track));
        } else {
            out.push(None);
        }
    }
    names.map(|_| out)
}

/// A blend space's phase moved on by `delta` seconds: through the weighted segments of its
/// clips' markers where they have the same markers, by the weighted cycle otherwise.
fn blend_advance(
    set: &ClipSet,
    clips: &[Arc<str>],
    weights: &[f32],
    speed: f32,
    from: f32,
    delta: f32,
) -> f32 {
    if let Some(tracks) = synced_tracks(set, clips, weights) {
        let mut lengths: Vec<f32> = Vec::new();
        for (track, &w) in tracks.iter().zip(weights) {
            let Some(track) = track else {
                continue;
            };
            if lengths.is_empty() {
                lengths = vec![0.0; track.names().len()];
            }
            for (length, segment) in lengths.iter_mut().zip(track.segments()) {
                *length += w * segment;
            }
        }
        return advance_segments(from, delta * speed, &lengths);
    }
    let cycle: f32 = clips
        .iter()
        .zip(weights)
        .filter_map(|(clip, &w)| set.clip(clip).map(|c| w * c.duration.max(1e-4)))
        .sum();
    if cycle > 0.0 {
        (from + delta * speed / cycle).rem_euclid(1.0)
    } else {
        from
    }
}

/// A clip's time at a phase: through its markers if it has them, as a fraction of its
/// length if not.
fn clip_time(track: Option<&SyncTrack>, phase: f32, duration: f32, looping: bool) -> f32 {
    match track {
        Some(track) => track.time_at(phase),
        None if looping => phase.rem_euclid(1.0) * duration,
        None => phase.clamp(0.0, 1.0) * duration,
    }
}

/// The inverse of [`clip_time`].
fn clip_phase(track: Option<&SyncTrack>, time: f32, duration: f32, looping: bool) -> f32 {
    match track {
        Some(track) => track.phase_at(time),
        None if duration <= 0.0 => 0.0,
        None if looping => (time / duration).rem_euclid(1.0),
        None => (time / duration).clamp(0.0, 1.0),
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
    root_motion_at(&set.skeleton, root, clip, pose, from, to, looping)
}

/// [`root_motion`] for a given root joint.
fn root_motion_at(
    skeleton: &Skeleton,
    root: usize,
    clip: &AnimationClip,
    pose: &mut Pose,
    from: f32,
    to: f32,
    looping: bool,
) -> RootMotion {
    let at = |time: f32| {
        let mut joints = skeleton.rest_pose();
        clip.sample(time, &mut joints);
        joints[root]
    };
    if root >= skeleton.joints.len() {
        return RootMotion::default();
    }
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
