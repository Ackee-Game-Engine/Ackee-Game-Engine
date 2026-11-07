//! Animation graphs on entities: the compiled graph, the pose expression it builds each tick,
//! and what the tick moves besides the pose.
//!
//! A character file names an `*.animgraph.ron`; the entity gets an [`AnimationGraph`] holding
//! the compiled [`Program`], one [`Instance`] of it, the [`ClipSet`] it can play and the state
//! its clip players and machines keep between ticks. Once a fixed step,
//! [`update_animation_graphs`] runs the graph, evaluates the pose expression it built, and
//! hands the result to the entity's [`Animator`] as a graph pose (see
//! [`Animator::set_graph_pose`]), its morph weights to [`MorphWeights`], its root motion to
//! the character controller or the transform, and its events to the engine-side queue and to
//! gameplay, which polls them with [`animation_events`].
//!
//! **Running the graph does not touch a joint.** Every `anim.*` native the VM calls adds one
//! [`PoseExpr`] to a [`PoseArena`] and hands back a handle; the arena is walked afterwards from
//! the output, so a state machine with ten states samples the clips of one. That is what makes
//! the VM's work independent of how many clips a character has.
//!
//! **Determinism.** Everything here runs in `FixedUpdate` at
//! [`ANIMATION_GRAPHS`](crate::game::labels::ANIMATION_GRAPHS), stepped by the fixed step
//! alone; entities are walked in entity order, the machines and the playback times are
//! `BTreeMap`s keyed by graph node id, and nothing reads the frame time, the camera or the
//! thread count. A tick that fails holds the last pose rather than falling to rest, so one bad
//! graph cannot make a character flicker.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_anim::graph::{ClipEvent, FiredEvent};
use ackee_anim::{ClipSet, GraphState, Pose, PoseArena, PoseExpr, PoseHandle, REST, RootMotion};
use ackee_anim::{
    DatabaseClip, FeatureWeights, MatchJoints, MotionDatabase, SyncMarker, TransitionBlend,
};
use ackee_anim::{RetargetProfile, StateMachineDef, TransitionDef, retarget_clip};
use ackee_asset::animation::{AnimationClip, JointPose, Skeleton};
use ackee_core::FixedTime;
use ackee_ecs::{Component, Entity, World};
use ackee_graph::{CompiledGraph, Host, Instance, NodeRegistry, Program, RuntimeError, Value, vm};
use ackee_physics::{CharacterController, Physics};
use ackee_ragdoll::{Ragdoll, RagdollMode};
use ackee_render::MorphWeights;
use ackee_render::animation::Animator;
use ackee_scene::Transform;
use ackee_scene::character::CharacterAsset;

/// The rate a clip retargeted from another skeleton is baked at, frames per second.
///
/// Retargeting resamples: the source's keys mean nothing on the target's bones, so the clip is
/// evaluated on a grid and rewritten. Sixty is the rate the clips of a character are usually
/// authored at, and above it the extra keys only cost memory.
pub const RETARGET_RATE: f32 = 60.0;

/// The component name animation events are published under, for engine-side subscribers.
///
/// It is not a component gameplay can subscribe to: the registry hands a published event to
/// `ScriptHost::subscribe` and `ScriptHost::take_events`, which is engine code, and never to a
/// module or a component graph. A script or a graph hears a notify by polling
/// [`animation_events`].
pub const ANIMATION_EVENTS: &str = "animation";

/// How long the ragdoll takes to fade in or out when a graph's `Ragdoll Blend` asks for it.
const RAGDOLL_FADE: f32 = 0.2;

/// Every `anim.*` native [`update_animation_graphs`] answers to, which must be every native in
/// [`ackee_graph::animation_nodes`] -- a pose node the engine does not implement would compile
/// and then quietly do nothing.
pub const HANDLED_NATIVES: &[&str] = &[
    "anim.clip",
    "anim.blend_space_1d",
    "anim.blend_space_2d",
    "anim.blend",
    "anim.layer",
    "anim.slot",
    "anim.additive",
    "anim.state_machine",
    "anim.motion_match",
    "anim.ragdoll_blend",
    "anim.full_body_ik",
    "anim.spline_ik",
    "anim.aim",
    "anim.constraint",
    "anim.spring",
    "anim.output",
    // Phase 80c and 80f.
    "anim.motion_match_database",
    "anim.aim_offset",
    "anim.distance_match",
    "anim.orientation_warp",
    "anim.slope_warp",
];

/// The rate a motion-matching database samples its clips at, frames per second.
pub const MATCH_RATE: f32 = 30.0;

/// A value a graph parameter can hold, in the shapes an ABI shim can pass by value.
#[derive(Debug, Clone, PartialEq)]
pub enum ParameterValue {
    Bool(bool),
    Int(i32),
    Float(f32),
    Vec2([f32; 2]),
    Vec3([f32; 3]),
    /// Text, and the name of an enumerator: the VM holds an enum as its index, and a name is
    /// what gameplay has, so a string that matches none of them is a failed set rather than a
    /// silent zero.
    Text(String),
}

impl ParameterValue {
    fn to_property(&self) -> ackee_reflect::PropertyValue {
        use ackee_reflect::PropertyValue as P;
        match self {
            Self::Bool(v) => P::Bool(*v),
            Self::Int(v) => P::I32(*v),
            Self::Float(v) => P::F32(*v),
            Self::Vec2(v) => P::Vec2(*v),
            Self::Vec3(v) => P::Vec3(*v),
            Self::Text(v) => P::String(v.clone()),
        }
    }

    fn from_value(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Bool(v) => Self::Bool(*v),
            Value::I32(v) | Value::Enum(v) => Self::Int(*v),
            Value::F32(v) => Self::Float(*v),
            Value::Vec2(v) => Self::Vec2(*v),
            Value::Vec3(v) => Self::Vec3(*v),
            Value::String(v) | Value::Asset(v) => Self::Text(v.to_string()),
            _ => return None,
        })
    }
}

/// An event a clip passed over this tick.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationEvent {
    pub entity: Entity,
    pub clip: String,
    pub name: String,
}

/// This tick's animation events, waiting to be read by engine code.
///
/// The queue is filled by [`update_animation_graphs`] and emptied by
/// [`drain_animation_events`], so whoever takes it takes it from everyone else. That is why it is
/// engine code's queue and not gameplay's: a script or a graph reads its own entity's events with
/// [`animation_events`], which takes nothing away from anyone.
#[derive(Debug, Default)]
pub struct AnimationEvents(pub Vec<AnimationEvent>);

/// Takes the animation events raised since they were last taken.
pub fn drain_animation_events(world: &mut World) -> Vec<AnimationEvent> {
    world
        .resource_mut::<AnimationEvents>()
        .map(|queue| std::mem::take(&mut queue.0))
        .unwrap_or_default()
}

/// The events one entity's graph fired during its most recent evaluation, in the order they
/// fired. Empty for an entity with no graph, and for a graph whose last tick failed.
///
/// This is what the ABI 1.14 polling calls answer from, and reading it takes nothing away: the
/// list stays as it is until [`update_animation_graphs`] evaluates that entity's graph again, so
/// every reader of that entity sees the same footstep once, whether it runs before or after the
/// graphs in the fixed step.
pub fn animation_events(world: &World, entity: Entity) -> &[FiredEvent] {
    world
        .get::<AnimationGraph>(entity)
        .map_or(&[], |graph| &graph.events)
}

/// An animation graph playing on an entity.
pub struct AnimationGraph {
    /// The graph file, relative to the asset directory.
    pub path: String,
    /// The asset directory, so that [`play_graph`] can find another graph later.
    asset_root: PathBuf,
    program: Arc<Program>,
    instance: Instance,
    arena: PoseArena,
    state: GraphState,
    clips: Arc<ClipSet>,
    machines: Arc<BTreeMap<String, StateMachineDef>>,
    /// Which graph node drives which machine, learnt from the last tick: the only place the
    /// two are seen together is the `anim.state_machine` call itself.
    machine_nodes: Vec<(String, u32)>,
    /// The last pose the graph produced, held when a tick fails.
    pose: Pose,
    root: RootMotion,
    /// Whether the character's root travel moves the entity.
    pub root_motion: bool,
    ragdoll_weight: Option<f32>,
    /// The motion-matching databases the graph's nodes asked for, by their clip lists.
    databases: BTreeMap<String, Arc<MotionDatabase>>,
    /// The joints a motion-matching database describes, if the skeleton has hips and feet.
    match_joints: Option<MatchJoints>,
    /// Where the entity was last tick and how fast it has been moving since, on the ground in
    /// its own space: what a motion-matching node's `FromController` asks for.
    last_position: Option<ackee_core::math::Vec3>,
    velocity: [f32; 2],
    /// What the last evaluation fired, kept rather than drained so that gameplay can poll it (see
    /// [`animation_events`]). Each evaluation replaces the lot, so an event is offered for exactly
    /// one fixed step however many components read it, and a tick that failed leaves none.
    events: Vec<FiredEvent>,
    /// Whether a runtime error has been reported for this entity; one line per graph, not one
    /// a tick.
    reported: bool,
    /// How each montage this graph played ended, by id (Phase 42d): the last
    /// [`MONTAGE_RESULTS_KEPT`], so a character playing one-shots all game keeps a bounded
    /// record.
    montage_results: BTreeMap<u32, ackee_anim::MontageResult>,
    /// The clips' float curves on the last tick (Phase 80a).
    curves: BTreeMap<String, f32>,
    /// What the character file names for Phase 80: databases, choosers, correctives, layers.
    animator: Arc<crate::animators::AnimatorAssets>,
    /// The layers linked now (Phase 80f).
    layers: ackee_anim::LinkedLayers,
    /// The model's morph target names, which corrective shapes name theirs from.
    morph_names: Vec<String>,
    /// Each chooser table's choice as of the last tick: the database and its tags.
    chosen: BTreeMap<String, (String, Vec<String>)>,
    /// The targets root motion is warped onto (ABI 1.51), the first warping and the rest
    /// waiting, in the order they were first set.
    warps: Vec<WarpTarget>,
    /// Whether this entity's ticks are written down for gameplay's questions, whatever the
    /// debugger does (ABI 1.51's `animation_match_state`).
    record_own: bool,
}

/// A target root motion is warped onto (Phase 80f, ABI 1.51's `animation_warp_target`).
#[derive(Debug, Clone, PartialEq)]
pub struct WarpTarget {
    pub name: String,
    /// Where the entity is to arrive, in its transform's space.
    pub position: ackee_core::math::Vec3,
    /// The seconds left until it does.
    pub seconds: f32,
}

/// What a graph's first motion-matching node chose on a tick, as gameplay asks after it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MatchChoice {
    pub clip: String,
    pub time: f32,
    /// The cheapest candidate's cost on a tick it searched, 0 on one it did not.
    pub cost: f32,
    pub searched: bool,
    pub switched: bool,
}

/// How many ended montages a graph remembers. Ids only grow, so the oldest go first; asked
/// after one that has gone, [`AnimationGraph::montage_state`] answers `Unknown`.
pub const MONTAGE_RESULTS_KEPT: usize = 64;

/// Where a montage is, as gameplay asks after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MontageState {
    /// No montage with that id was played on this graph.
    Unknown,
    Playing,
    Completed,
    Interrupted,
    Stopped,
}

impl Component for AnimationGraph {}

impl std::fmt::Debug for AnimationGraph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnimationGraph")
            .field("path", &self.path)
            .field("root_motion", &self.root_motion)
            .finish_non_exhaustive()
    }
}

impl AnimationGraph {
    /// A graph ready to run: the program, a fresh instance of it and the clips it can play.
    pub fn new(
        path: impl Into<String>,
        asset_root: impl Into<PathBuf>,
        program: Arc<Program>,
        clips: Arc<ClipSet>,
    ) -> Self {
        let machines = Arc::new(machine_definitions(program.graph()));
        let pose = Pose::rest(&clips.skeleton, clips.morphs);
        let match_joints = match_joints(&clips);
        Self {
            path: path.into(),
            asset_root: asset_root.into(),
            instance: program.instantiate(),
            program,
            arena: PoseArena::default(),
            state: GraphState::default(),
            clips,
            machines,
            machine_nodes: Vec::new(),
            pose,
            root: RootMotion::default(),
            root_motion: false,
            ragdoll_weight: None,
            databases: BTreeMap::new(),
            match_joints,
            last_position: None,
            velocity: [0.0, 0.0],
            events: Vec::new(),
            reported: false,
            montage_results: BTreeMap::new(),
            curves: BTreeMap::new(),
            animator: Arc::default(),
            layers: ackee_anim::LinkedLayers::default(),
            morph_names: Vec::new(),
            chosen: BTreeMap::new(),
            warps: Vec::new(),
            record_own: false,
        }
    }

    /// Gives the graph what the character file names for Phase 80 (databases and choosers
    /// for its Motion Match Database nodes, corrective shapes, linked layers) and the model's
    /// morph target names, which the corrective shapes are found by.
    pub fn set_animator_assets(
        &mut self,
        assets: Arc<crate::animators::AnimatorAssets>,
        morph_names: Vec<String>,
    ) {
        self.animator = assets;
        self.morph_names = morph_names;
    }

    /// The clips' float curves as of the last tick, by name (Phase 80a).
    pub fn curves(&self) -> &BTreeMap<String, f32> {
        &self.curves
    }

    /// One float curve's value as of the last tick; `None` when no clip playing carries it.
    pub fn curve(&self, name: &str) -> Option<f32> {
        self.curves.get(name).copied()
    }

    /// Links one of the character file's layers (Phase 80f): its clips play instead of the
    /// ones they substitute from the next tick, over any linked before. False for a layer the
    /// file has not got.
    pub fn link_layer(&mut self, name: &str) -> bool {
        let Some(clips) = self.animator.layers.get(name).cloned() else {
            return false;
        };
        self.layers.link(name, clips);
        true
    }

    /// Links a layer of substitutions given here rather than in the file.
    pub fn link_layer_clips(&mut self, name: &str, clips: BTreeMap<String, String>) {
        self.layers.link(name, clips);
    }

    /// Unlinks a layer; whether it was linked.
    pub fn unlink_layer(&mut self, name: &str) -> bool {
        self.layers.unlink(name)
    }

    /// The layers linked, oldest first.
    pub fn linked_layers(&self) -> Vec<&str> {
        self.layers.names()
    }

    /// Whether each of this graph's ticks is written down (Phase 80e), from the next one, as the
    /// animation debugger writes every graph's down while it records: what [`Self::debug`] and
    /// [`Self::match_choice`] read.
    pub fn set_record_debug(&mut self, record: bool) {
        self.record_own = record;
        self.state.record_debug = record;
    }

    /// Whether this graph's ticks are written down for itself ([`Self::set_record_debug`]).
    pub fn records_debug(&self) -> bool {
        self.record_own
    }

    /// What the first motion-matching node chose on the last tick, if that tick was written
    /// down ([`Self::set_record_debug`]) and the graph has one.
    pub fn match_choice(&self) -> Option<MatchChoice> {
        if !self.state.record_debug {
            return None;
        }
        let choice = self.state.debug().matches.first()?;
        Some(MatchChoice {
            clip: choice.clip.clone(),
            time: choice.time,
            cost: choice.candidates.first().map_or(0.0, |c| c.cost),
            searched: choice.searched,
            switched: choice.switched,
        })
    }

    /// Whether the notify state `state` is open: walking the last tick's events in order, its
    /// last `<state>:begin` or `<state>:tick` came after its last `<state>:end`.
    pub fn notify_active(&self, state: &str) -> bool {
        let mut open = false;
        for event in &self.events {
            let Some(phase) = event
                .name
                .strip_prefix(state)
                .and_then(|rest| rest.strip_prefix(':'))
            else {
                continue;
            };
            match phase {
                "begin" | "tick" => open = true,
                "end" => open = false,
                _ => {}
            }
        }
        open
    }

    /// Warps root motion onto `position` (the transform's space) over the next `seconds`
    /// (ABI 1.51, Phase 80f): each fixed tick the clips' travel is turned and scaled by
    /// [`ackee_anim::extras::warp_step`] so the steps left add up to the way left. Setting a
    /// name already set moves its target and restarts its time; names warp one after another.
    /// False, changing nothing, while root motion is off, for an empty name, a position that is
    /// not finite and `seconds` not above zero.
    pub fn set_warp_target(
        &mut self,
        name: &str,
        position: ackee_core::math::Vec3,
        seconds: f32,
    ) -> bool {
        if !self.root_motion
            || name.is_empty()
            || !position.is_finite()
            || !seconds.is_finite()
            || seconds <= 0.0
        {
            return false;
        }
        match self.warps.iter_mut().find(|w| w.name == name) {
            Some(warp) => {
                warp.position = position;
                warp.seconds = seconds;
            }
            None => self.warps.push(WarpTarget {
                name: name.to_owned(),
                position,
                seconds,
            }),
        }
        true
    }

    /// Stops the warp `name`. Whether it was set.
    pub fn clear_warp(&mut self, name: &str) -> bool {
        let before = self.warps.len();
        self.warps.retain(|w| w.name != name);
        self.warps.len() != before
    }

    /// The warps set, the first warping now.
    pub fn warps(&self) -> &[WarpTarget] {
        &self.warps
    }

    /// What the last tick looked like to the animation debugger.
    pub fn debug(&self) -> &ackee_anim::AnimDebug {
        self.state.debug()
    }

    /// Each chooser's choice, from the parameters as they stand.
    fn choose(&mut self) {
        if self.animator.choosers.is_empty() {
            return;
        }
        use ackee_anim::motion_assets::ChooserValue;
        let program = self.program.clone();
        let instance = &self.instance;
        let lookup = |name: &str| {
            Some(match instance.variable(&program, name)? {
                Value::Bool(v) => ChooserValue::Bool(*v),
                Value::F32(v) => ChooserValue::Number(*v),
                Value::I32(v) | Value::Enum(v) => ChooserValue::Number(*v as f32),
                Value::String(v) | Value::Asset(v) => ChooserValue::Text(v.to_string()),
                _ => return None,
            })
        };
        let mut chosen = BTreeMap::new();
        for (path, table) in &self.animator.choosers {
            if let Some(choice) = table.choose(lookup) {
                chosen.insert(
                    path.clone(),
                    (choice.database.to_owned(), choice.tags.to_vec()),
                );
            }
        }
        self.chosen = chosen;
    }

    /// Plays a montage into a slot of the graph (Phase 42d), from `section` if it names one,
    /// returning its id. A montage already playing there is interrupted, and says so.
    pub fn play_montage(
        &mut self,
        slot: &str,
        montage: ackee_anim::Montage,
        section: Option<&str>,
    ) -> u32 {
        let mut montage = montage;
        montage.clip = self.layers.resolve(&montage.clip).to_owned();
        let id = self.state.play_montage(slot, montage, section);
        self.collect_montage_ends();
        id
    }

    /// Eases a slot's montage out over `seconds`. Whether one was playing.
    pub fn stop_montage(&mut self, slot: &str, seconds: f32) -> bool {
        self.state.stop_montage(slot, seconds)
    }

    /// Jumps a slot's montage to one of its sections. Whether it could.
    pub fn jump_montage(&mut self, slot: &str, section: &str) -> bool {
        self.state.jump_montage(slot, section)
    }

    /// Where the montage `id` is.
    pub fn montage_state(&self, id: u32) -> MontageState {
        if let Some(result) = self.montage_results.get(&id) {
            return match result {
                ackee_anim::MontageResult::Completed => MontageState::Completed,
                ackee_anim::MontageResult::Interrupted => MontageState::Interrupted,
                ackee_anim::MontageResult::Stopped => MontageState::Stopped,
            };
        }
        match self.state.montage_playing(id) {
            true => MontageState::Playing,
            false => MontageState::Unknown,
        }
    }

    fn collect_montage_ends(&mut self) {
        for end in self.state.take_montage_ends() {
            self.montage_results.insert(end.id, end.result);
        }
        while self.montage_results.len() > MONTAGE_RESULTS_KEPT {
            self.montage_results.pop_first();
        }
    }

    /// Notes where the entity is, before a tick: its velocity since the last one, in its own
    /// space, is what motion matching's `FromController` follows.
    fn observe(&mut self, transform: Option<&Transform>, step: f32) {
        let Some(transform) = transform else {
            self.velocity = [0.0, 0.0];
            return;
        };
        let here = transform.translation;
        self.velocity = match self.last_position {
            Some(last) if step > 0.0 => {
                let local = transform.rotation.inverse() * ((here - last) / step);
                [local.x, local.z]
            }
            _ => [0.0, 0.0],
        };
        self.last_position = Some(here);
    }

    /// The game's asset directory, which montage files are read from.
    pub fn asset_root(&self) -> &std::path::Path {
        &self.asset_root
    }

    /// The pose the last tick produced.
    pub fn pose(&self) -> &Pose {
        &self.pose
    }

    /// The travel the last tick's clips took out of the pose, in the character's space: what
    /// root motion moves the entity by when [`Self::root_motion`] is on, and what stride
    /// warping compares the entity's own movement with either way. Zero for a graph whose
    /// character does not extract root motion.
    pub fn root_travel(&self) -> RootMotion {
        self.root
    }

    /// Every parameter, in name order. What replication walks, so that a client reading the
    /// values back matches them to the names the same way without the names being sent.
    pub fn parameters(&self) -> Vec<(String, ParameterValue)> {
        let mut out: Vec<(String, ParameterValue)> = self
            .program
            .graph()
            .variables
            .iter()
            .filter_map(|variable| {
                let value = self.instance.variable(&self.program, &variable.name)?;
                Some((variable.name.clone(), ParameterValue::from_value(value)?))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Sets one parameter. False for a name the graph has not got and a value of the wrong
    /// type.
    pub fn set(&mut self, name: &str, value: &ParameterValue) -> bool {
        let program = self.program.clone();
        self.instance
            .set_variable(&program, name, &value.to_property())
            .is_ok()
    }

    /// The state a machine is in, by the name the graph gives it.
    pub fn machine_state(&self, machine: &str) -> Option<&str> {
        let node = self
            .machine_nodes
            .iter()
            .find(|(name, _)| name == machine)
            .map(|(_, node)| *node)?;
        let def = self.machines.get(machine)?;
        let state = self.state.machine(node)?;
        def.states.get(state.current).map(String::as_str)
    }

    /// Whether the graph's rig nodes write down what they did each tick, for the rig debugger
    /// (Phase 65c).
    pub fn set_record_rig(&mut self, record: bool) {
        self.state.record_rig = record;
    }

    /// What each rig node did on the last tick, in the order they ran.
    pub fn rig_steps(&self) -> &[ackee_anim::RigStep] {
        self.state.rig_steps()
    }

    /// The skeleton the graph poses.
    pub fn skeleton(&self) -> &Arc<ackee_asset::animation::Skeleton> {
        &self.clips.skeleton
    }

    /// Runs one tick: the graph builds its pose expression, the expression is evaluated, and
    /// the pose, the root motion and the events are kept. Returns whether the graph ran; a
    /// graph that failed keeps the pose it last produced.
    fn tick(&mut self, step: f32, world: ackee_core::math::Mat4) -> Result<(), RuntimeError> {
        self.arena.clear();
        self.machine_nodes.clear();
        self.choose();
        let program = self.program.clone();
        let mut host = ArenaHost {
            arena: &mut self.arena,
            machines: &mut self.machine_nodes,
            clips: &self.clips,
            databases: &mut self.databases,
            match_joints: self.match_joints,
            velocity: self.velocity,
            layers: &self.layers,
            animator: &self.animator,
            chosen: &self.chosen,
        };
        let result = vm::evaluate(&program, &mut self.instance, &mut host, step);
        if let Err(error) = result {
            self.events.clear();
            return Err(error);
        }
        let (pose, output) =
            self.state
                .evaluate_in(&self.arena, &self.clips, &self.machines, step, world);
        self.pose = pose;
        self.root = output.root_motion;
        self.events = output.events;
        self.curves = output.curves;
        if !self.animator.correctives.is_empty() {
            let weights = ackee_anim::extras::corrective_weights(
                &self.animator.correctives,
                &self.clips.skeleton,
                &self.pose.joints,
                &self.morph_names,
            );
            for (index, weight) in weights {
                if let Some(slot) = self.pose.morphs.get_mut(index) {
                    *slot = weight;
                }
            }
        }
        self.collect_montage_ends();
        self.ragdoll_weight = self.arena.ragdoll_weight;
        Ok(())
    }
}

/// The machines a compiled graph declares, as the evaluator wants them: states by index in the
/// asset's order, and transitions in the asset's order, which is the order the graph passes
/// their conditions in.
///
/// A transition naming a state that is not there keeps its place (its `from` is a state index
/// nothing is ever in), because dropping it would shift every later condition by one.
fn machine_definitions(graph: &CompiledGraph) -> BTreeMap<String, StateMachineDef> {
    graph
        .state_machines
        .iter()
        .map(|machine| {
            let states: Vec<String> = machine.states.iter().map(|s| s.name.clone()).collect();
            let index = |name: &str| states.iter().position(|s| s == name).unwrap_or(usize::MAX);
            let def = StateMachineDef {
                entry: states
                    .iter()
                    .position(|s| *s == machine.entry)
                    .unwrap_or_default(),
                transitions: machine
                    .transitions
                    .iter()
                    .map(|t| TransitionDef {
                        from: index(&t.from),
                        to: index(&t.to),
                        duration: t.duration,
                        priority: t.priority,
                        automatic: t.automatic,
                        blend: match t.blend {
                            ackee_graph::TransitionBlend::CrossFade => TransitionBlend::CrossFade,
                            ackee_graph::TransitionBlend::Inertialize => {
                                TransitionBlend::Inertialize
                            }
                        },
                    })
                    .collect(),
                states,
            };
            (machine.name.clone(), def)
        })
        .collect()
}

/// The host an animation graph reaches: every `anim.*` native becomes one node of the tick's
/// pose arena, and nothing else is offered -- an animation graph has no component fields, no
/// libraries and no RPCs, and asking for one is an error that names it.
struct ArenaHost<'a> {
    arena: &'a mut PoseArena,
    machines: &'a mut Vec<(String, u32)>,
    clips: &'a ClipSet,
    databases: &'a mut BTreeMap<String, Arc<MotionDatabase>>,
    match_joints: Option<MatchJoints>,
    /// The entity's velocity on the ground, in its own space.
    velocity: [f32; 2],
    /// The layers linked, whose clips the graph's clip names resolve to (Phase 80f).
    layers: &'a ackee_anim::LinkedLayers,
    animator: &'a crate::animators::AnimatorAssets,
    chosen: &'a BTreeMap<String, (String, Vec<String>)>,
}

/// The joints motion matching describes a frame by: the root-motion joint (or the hips), the
/// hips and the feet, by the humanoid roles the skeleton's names play.
fn match_joints(clips: &ClipSet) -> Option<MatchJoints> {
    let profile = RetargetProfile::detect(&clips.skeleton);
    let joint = |role: &str| {
        profile
            .roles
            .get(role)
            .and_then(|name| clips.skeleton.joint_index(name))
    };
    let hips = joint("hips")?;
    Some(MatchJoints {
        root: clips.root_joint.unwrap_or(hips),
        hips,
        left_foot: joint("leftFoot")?,
        right_foot: joint("rightFoot")?,
    })
}

/// A pin's sync group: empty text is none.
fn sync_group(args: &[Value], at: usize) -> Option<Arc<str>> {
    args.get(at)
        .and_then(Value::as_str)
        .filter(|group| !group.is_empty())
        .map(Arc::from)
}

fn vec3(native: &str, args: &[Value], at: usize) -> Result<ackee_core::math::Vec3, String> {
    match args.get(at) {
        Some(Value::Vec3(v)) => Ok(ackee_core::math::Vec3::from_array(*v)),
        _ => Err(wrong(native, "a value that is not a 3D vector")),
    }
}

fn vec2(native: &str, args: &[Value], at: usize) -> Result<[f32; 2], String> {
    match args.get(at) {
        Some(Value::Vec2(v)) => Ok(*v),
        _ => Err(wrong(native, "a value that is not a 2D vector")),
    }
}

impl ArenaHost<'_> {
    /// The database for a motion-matching node's clips, built the first time it is asked
    /// for. No clips listed is every clip the character has, each looping.
    fn database(&mut self, native: &str, args: &[Value]) -> Result<Arc<MotionDatabase>, String> {
        let names: Vec<String> = items(native, args, 1)?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect();
        let looping: Vec<bool> = items(native, args, 2)?
            .iter()
            .map(|v| v.as_bool().unwrap_or(true))
            .collect();
        let mut clips: Vec<DatabaseClip> = names
            .into_iter()
            .enumerate()
            .map(|(i, name)| DatabaseClip {
                name,
                looping: looping.get(i).copied().unwrap_or(true),
            })
            .collect();
        if clips.is_empty() {
            let mut seen = std::collections::BTreeSet::new();
            clips = self
                .clips
                .clips
                .iter()
                .filter(|clip| seen.insert(clip.name.clone()))
                .map(|clip| DatabaseClip {
                    name: clip.name.clone(),
                    looping: true,
                })
                .collect();
        }
        let key: String = clips
            .iter()
            .map(|c| format!("{}:{}\n", c.name, u8::from(c.looping)))
            .collect();
        if let Some(database) = self.databases.get(&key) {
            return Ok(database.clone());
        }
        let joints = self.match_joints.ok_or_else(|| {
            format!("`{native}` needs a skeleton whose hips and feet can be told apart")
        })?;
        let database = Arc::new(MotionDatabase::build(
            self.clips,
            joints,
            &clips,
            MATCH_RATE,
            FeatureWeights::default(),
        ));
        self.databases.insert(key, database.clone());
        Ok(database)
    }
}

impl ArenaHost<'_> {
    /// A clip name as the linked layers have it.
    fn clip_name(&self, name: Arc<str>) -> Arc<str> {
        if self.layers.is_empty() {
            return name;
        }
        match self.layers.resolve(&name) {
            resolved if resolved == &*name => name,
            resolved => Arc::from(resolved),
        }
    }

    /// The database a Motion Match Database node names (a `*.mmdb.ron`, or a `*.chooser.ron`
    /// whose choice is taken), with the chosen tags' clips only, built the first time.
    fn named_database(&mut self, native: &str, path: &str) -> Result<Arc<MotionDatabase>, String> {
        let (database, tags) = match self.chosen.get(path) {
            Some((database, tags)) => (database.as_str(), tags.clone()),
            None if path.ends_with(ackee_anim::motion_assets::CHOOSER_SUFFIX) => {
                return Err(format!(
                    "`{native}`: the chooser `{path}` picks nothing, or the character does not \
                     list it in `motion_databases`"
                ));
            }
            None => (path, Vec::new()),
        };
        let asset = self.animator.databases.get(database).ok_or_else(|| {
            format!("`{native}`: the character does not list `{database}` in `motion_databases`")
        })?;
        let key = format!("mmdb:{database}|{}", tags.join(","));
        if let Some(found) = self.databases.get(&key) {
            return Ok(found.clone());
        }
        let allowed = asset.allowed(&tags);
        let clips: Vec<DatabaseClip> = asset
            .clip_list()
            .into_iter()
            .zip(allowed)
            .filter(|(_, ok)| *ok)
            .map(|(clip, _)| clip)
            .collect();
        let joints = self.match_joints.ok_or_else(|| {
            format!("`{native}` needs a skeleton whose hips and feet can be told apart")
        })?;
        let built = Arc::new(MotionDatabase::build(
            self.clips,
            joints,
            &clips,
            asset.rate,
            asset.weights.into(),
        ));
        self.databases.insert(key, built.clone());
        Ok(built)
    }
}

fn wrong(native: &str, what: &str) -> String {
    format!("`{native}` was given {what}")
}

fn node_id(native: &str, args: &[Value]) -> Result<u32, String> {
    match args.first() {
        Some(Value::U32(id)) => Ok(*id),
        _ => Err(wrong(native, "no node id")),
    }
}

fn number(native: &str, args: &[Value], at: usize) -> Result<f32, String> {
    args.get(at)
        .and_then(Value::as_f32)
        .ok_or_else(|| wrong(native, "a value that is not a number"))
}

fn flag(native: &str, args: &[Value], at: usize) -> Result<bool, String> {
    args.get(at)
        .and_then(Value::as_bool)
        .ok_or_else(|| wrong(native, "a value that is not a boolean"))
}

fn text(native: &str, args: &[Value], at: usize) -> Result<Arc<str>, String> {
    args.get(at)
        .and_then(Value::as_str)
        .map(Arc::from)
        .ok_or_else(|| wrong(native, "a value that is not text"))
}

fn handle(native: &str, args: &[Value], at: usize) -> Result<PoseHandle, String> {
    args.get(at)
        .and_then(Value::as_pose)
        .ok_or_else(|| wrong(native, "a value that is not a pose"))
}

fn items<'a>(native: &str, args: &'a [Value], at: usize) -> Result<&'a [Value], String> {
    match args.get(at) {
        Some(Value::Array(items)) => Ok(items),
        _ => Err(wrong(native, "a value that is not a list")),
    }
}

impl Host for ArenaHost<'_> {
    fn call_native(&mut self, name: &str, args: &[Value]) -> Result<Option<Value>, String> {
        let node = node_id(name, args)?;
        let handle = match name {
            "anim.clip" => self.arena.push(PoseExpr::Clip {
                node,
                clip: self.clip_name(text(name, args, 1)?),
                speed: number(name, args, 2)?,
                looping: flag(name, args, 3)?,
                start: number(name, args, 4)?,
                sync_group: sync_group(args, 5),
            }),
            "anim.blend_space_1d" => {
                let clips: Vec<Arc<str>> = items(name, args, 1)?
                    .iter()
                    .filter_map(|v| v.as_str().map(Arc::from))
                    .map(|clip| self.clip_name(clip))
                    .collect();
                let positions: Vec<f32> = items(name, args, 2)?
                    .iter()
                    .filter_map(Value::as_f32)
                    .collect();
                let handle = self.arena.blend_space_1d(
                    node,
                    clips,
                    &positions,
                    number(name, args, 3)?,
                    number(name, args, 4)?,
                );
                if let Some(group) = sync_group(args, 5) {
                    self.arena.set_sync_group(handle, &group);
                }
                handle
            }
            "anim.blend_space_2d" => {
                let clips: Vec<Arc<str>> = items(name, args, 1)?
                    .iter()
                    .filter_map(|v| v.as_str().map(Arc::from))
                    .map(|clip| self.clip_name(clip))
                    .collect();
                let positions: Vec<[f32; 2]> = items(name, args, 2)?
                    .iter()
                    .filter_map(|v| match v {
                        Value::Vec2(point) => Some(*point),
                        _ => None,
                    })
                    .collect();
                let point = match args.get(3) {
                    Some(Value::Vec2(point)) => *point,
                    _ => return Err(wrong(name, "a sample point that is not a 2D vector")),
                };
                let handle = self.arena.blend_space_2d(
                    node,
                    clips,
                    &positions,
                    point,
                    number(name, args, 4)?,
                );
                if let Some(group) = sync_group(args, 5) {
                    self.arena.set_sync_group(handle, &group);
                }
                handle
            }
            "anim.motion_match" => {
                let database = self.database(name, args)?;
                let from_controller = flag(name, args, 5)?;
                self.arena.push(PoseExpr::MotionMatch {
                    node,
                    database,
                    velocity: if from_controller {
                        self.velocity
                    } else {
                        vec2(name, args, 3)?
                    },
                    facing: vec2(name, args, 4)?,
                    interval: number(name, args, 6)?,
                    bias: number(name, args, 7)?,
                    blend: number(name, args, 8)?,
                })
            }
            "anim.motion_match_database" => {
                let path = text(name, args, 1)?;
                let database = self.named_database(name, &path)?;
                let from_controller = flag(name, args, 4)?;
                self.arena.push(PoseExpr::MotionMatch {
                    node,
                    database,
                    velocity: if from_controller {
                        self.velocity
                    } else {
                        vec2(name, args, 2)?
                    },
                    facing: vec2(name, args, 3)?,
                    interval: number(name, args, 5)?,
                    bias: number(name, args, 6)?,
                    blend: number(name, args, 7)?,
                })
            }
            "anim.aim_offset" => {
                let clips: Vec<Arc<str>> = items(name, args, 1)?
                    .iter()
                    .filter_map(|v| v.as_str().map(Arc::from))
                    .map(|clip| self.clip_name(clip))
                    .collect();
                let positions: Vec<[f32; 2]> = items(name, args, 2)?
                    .iter()
                    .filter_map(|v| match v {
                        Value::Vec2(point) => Some(*point),
                        _ => None,
                    })
                    .collect();
                self.arena.push(PoseExpr::AimOffset {
                    node,
                    base: handle(name, args, 3)?,
                    clips,
                    positions,
                    point: vec2(name, args, 4)?,
                    reference: self.clip_name(text(name, args, 5)?),
                    weight: number(name, args, 6)?,
                })
            }
            "anim.distance_match" => self.arena.push(PoseExpr::DistanceMatch {
                node,
                clip: self.clip_name(text(name, args, 1)?),
                distance: number(name, args, 2)?,
                start: flag(name, args, 3)?,
            }),
            "anim.orientation_warp" => self.arena.push(PoseExpr::OrientationWarp {
                node,
                source: handle(name, args, 1)?,
                angle: number(name, args, 2)?,
                weight: number(name, args, 3)?,
            }),
            "anim.slope_warp" => self.arena.push(PoseExpr::SlopeWarp {
                node,
                source: handle(name, args, 1)?,
                normal: vec3(name, args, 2)?,
                weight: number(name, args, 3)?,
            }),
            "anim.blend" => self.arena.push(PoseExpr::Blend {
                a: handle(name, args, 1)?,
                b: handle(name, args, 2)?,
                alpha: number(name, args, 3)?,
            }),
            "anim.layer" => self.arena.push(PoseExpr::Layer {
                base: handle(name, args, 1)?,
                layer: handle(name, args, 2)?,
                weight: number(name, args, 3)?,
                mask_root: text(name, args, 4)?,
            }),
            "anim.slot" => self.arena.push(PoseExpr::Slot {
                source: handle(name, args, 1)?,
                name: text(name, args, 2)?,
                mask_root: text(name, args, 3)?,
            }),
            "anim.additive" => self.arena.push(PoseExpr::Additive {
                base: handle(name, args, 1)?,
                additive: handle(name, args, 2)?,
                weight: number(name, args, 3)?,
            }),
            "anim.state_machine" => {
                let machine = text(name, args, 1)?;
                let states: Vec<PoseHandle> = items(name, args, 2)?
                    .iter()
                    .map(|v| v.as_pose().unwrap_or(REST))
                    .collect();
                let conditions: Vec<bool> = items(name, args, 3)?
                    .iter()
                    .map(|v| v.as_bool().unwrap_or(false))
                    .collect();
                self.machines.push((machine.to_string(), node));
                self.arena.push(PoseExpr::StateMachine {
                    node,
                    machine,
                    states,
                    conditions,
                })
            }
            // Phase 65b's rig nodes: corrections of the pose they are given.
            "anim.full_body_ik" => {
                use ackee_anim::Effector;
                let mut effectors = Vec::with_capacity(6);
                let order = [
                    Effector::Hips,
                    Effector::Head,
                    Effector::LeftHand,
                    Effector::RightHand,
                    Effector::LeftFoot,
                    Effector::RightFoot,
                ];
                for (index, effector) in order.into_iter().enumerate() {
                    let at = 2 + index * 2;
                    effectors.push((
                        effector,
                        vec3(name, args, at)?,
                        number(name, args, at + 1)?.clamp(0.0, 1.0),
                    ));
                }
                self.arena.push(PoseExpr::FullBodyIk {
                    node,
                    source: handle(name, args, 1)?,
                    effectors,
                    pin_feet: flag(name, args, 14)?,
                })
            }
            "anim.spline_ik" => self.arena.push(PoseExpr::SplineIk {
                node,
                source: handle(name, args, 1)?,
                root: text(name, args, 2)?,
                tip: text(name, args, 3)?,
                target: vec3(name, args, 4)?,
                weight: number(name, args, 5)?,
            }),
            "anim.aim" => self.arena.push(PoseExpr::Aim {
                node,
                source: handle(name, args, 1)?,
                joint: text(name, args, 2)?,
                axis: vec3(name, args, 3)?,
                target: vec3(name, args, 4)?,
                weight: number(name, args, 5)?,
            }),
            "anim.constraint" => {
                let kind = text(name, args, 2)?;
                let kind = ackee_anim::ConstraintKind::parse(&kind).ok_or_else(|| {
                    format!("`{name}`: `{kind}` is not Parent, Point, Orient or Copy")
                })?;
                self.arena.push(PoseExpr::Constraint {
                    node,
                    source: handle(name, args, 1)?,
                    kind,
                    joint: text(name, args, 3)?,
                    target: text(name, args, 4)?,
                    weight: number(name, args, 5)?,
                })
            }
            "anim.spring" => self.arena.push(PoseExpr::Spring {
                node,
                source: handle(name, args, 1)?,
                root: text(name, args, 2)?,
                tip: text(name, args, 3)?,
                stiffness: number(name, args, 4)?,
                damping: number(name, args, 5)?,
                gravity: number(name, args, 6)?,
                weight: number(name, args, 7)?,
            }),
            // The blend is not part of the pose: the ragdoll owns the pose it puts over the
            // animation, and what the graph says here is how much of it it wants.
            "anim.ragdoll_blend" => {
                let pose = handle(name, args, 1)?;
                self.arena.ragdoll_weight = Some(number(name, args, 2)?.clamp(0.0, 1.0));
                pose
            }
            "anim.output" => {
                self.arena.output = handle(name, args, 1)?;
                return Ok(None);
            }
            other => return Err(format!("no animation node `{other}`")),
        };
        Ok(Some(Value::Pose(handle)))
    }

    fn call_component(
        &mut self,
        _: u64,
        component: &str,
        function: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err(format!(
            "an animation graph cannot call `{component}.{function}`"
        ))
    }

    fn call_library(
        &mut self,
        library: &str,
        function: &str,
        _: &[Value],
    ) -> Result<Vec<Value>, String> {
        Err(format!(
            "an animation graph cannot call `{library}.{function}`"
        ))
    }

    fn get_field(&mut self, _: u64, component: &str, field: &str) -> Result<Value, String> {
        Err(format!(
            "an animation graph cannot read `{component}.{field}`"
        ))
    }

    fn set_field(&mut self, _: u64, component: &str, field: &str, _: &Value) -> Result<(), String> {
        Err(format!(
            "an animation graph cannot write `{component}.{field}`"
        ))
    }
}

// ----- Loading ---------------------------------------------------------------------------

/// Compiles an animation graph file. The error names the file and every diagnostic, because a
/// graph that will not compile is something to fix, not something to shrug at.
pub fn compile_animation_graph(path: &Path) -> Result<Program, String> {
    let asset = ackee_graph::GraphAsset::load(path).map_err(|e| e.to_string())?;
    if !asset.is_animation() {
        return Err(format!(
            "`{}` is not an animation graph (its `kind` is not `Animation`)",
            path.display()
        ));
    }
    let output = asset.compile(&NodeRegistry::with_builtins());
    match output.graph {
        Some(graph) => Ok(Program::new(graph)),
        None => {
            let messages: Vec<String> = output.errors().map(ToString::to_string).collect();
            Err(format!(
                "`{}` does not compile: {}",
                path.display(),
                messages.join("; ")
            ))
        }
    }
}

/// What a character can play: its own clips, plus every clip of the models its file lists
/// under `animations`, retargeted onto its skeleton where the two skeletons differ.
///
/// "Differ" means the joint names in a different order, or names the other has not got. Two
/// models exported from the same rig share their skeleton exactly, and then the clips are
/// taken as they are -- retargeting a clip onto the skeleton it was made for would resample it
/// for nothing and lose a little of it in the process.
pub fn build_clip_set(
    skeleton: Arc<Skeleton>,
    clips: Arc<Vec<AnimationClip>>,
    morphs: usize,
    asset: &CharacterAsset,
    libraries: &[(Arc<Skeleton>, Arc<Vec<AnimationClip>>)],
    profile: Option<&RetargetProfile>,
) -> ClipSet {
    build_clip_set_with(
        skeleton,
        clips,
        morphs,
        asset,
        libraries,
        profile,
        &crate::animators::AnimatorAssets::default(),
    )
}

/// [`build_clip_set`] with what the character names for Phase 80: libraries with other
/// skeletons retargeted by its chain map where it has one (any skeleton, quadrupeds
/// included), the mirrored clips its motion-matching databases ask for, and its notify states
/// and float curves.
pub fn build_clip_set_with(
    skeleton: Arc<Skeleton>,
    clips: Arc<Vec<AnimationClip>>,
    morphs: usize,
    asset: &CharacterAsset,
    libraries: &[(Arc<Skeleton>, Arc<Vec<AnimationClip>>)],
    profile: Option<&RetargetProfile>,
    animator: &crate::animators::AnimatorAssets,
) -> ClipSet {
    let target_profile = match profile {
        Some(profile) => profile.clone(),
        None => RetargetProfile::detect(&skeleton),
    };
    let mut all: Vec<AnimationClip> = (*clips).clone();
    for (source_skeleton, source_clips) in libraries {
        if same_skeleton(&skeleton, source_skeleton) {
            all.extend(source_clips.iter().cloned());
            continue;
        }
        if let Some(map) = &animator.chain_map {
            match ackee_anim::ChainRetargeter::new(source_skeleton, &skeleton, map) {
                Ok(retargeter) => {
                    all.extend(
                        source_clips
                            .iter()
                            .map(|clip| retargeter.retarget_clip(clip, RETARGET_RATE)),
                    );
                    continue;
                }
                Err(error) => ackee_core::log::warn!(
                    %error,
                    "the chain map does not fit a clip library; it is retargeted by humanoid roles",
                ),
            }
        }
        let source_profile = RetargetProfile::detect(source_skeleton);
        for clip in source_clips.iter() {
            match retarget_clip(
                clip,
                (source_skeleton, &source_profile),
                (&skeleton, &target_profile),
                RETARGET_RATE,
            ) {
                Some(baked) => all.push(baked),
                None => ackee_core::log::warn!(
                    clip = %clip.name,
                    "the clip's skeleton shares no humanoid roles with the character's; it is not playable",
                ),
            }
        }
    }
    let mirrored = crate::animators::mirrored_clips(&skeleton, &all, animator);
    all.extend(mirrored);
    let mut set = ClipSet::new(skeleton.clone(), Arc::new(all), morphs);
    crate::animators::author_clip_set(&mut set, asset);
    for (clip, events) in &asset.events {
        set.set_events(
            clip,
            events
                .iter()
                .map(|event| ClipEvent {
                    time: event.time,
                    name: event.name.clone(),
                })
                .collect(),
        );
    }
    for (clip, markers) in &asset.sync_markers {
        let markers: Vec<SyncMarker> = markers
            .iter()
            .map(|marker| SyncMarker {
                time: marker.time,
                name: marker.name.clone(),
            })
            .collect();
        set.set_markers(clip, &markers);
    }
    if asset.foot_sync_markers {
        let foot = |role: &str| {
            target_profile
                .roles
                .get(role)
                .and_then(|joint| skeleton.joint_index(joint))
        };
        set.detect_foot_markers(foot("leftFoot"), foot("rightFoot"));
    }
    if asset.root_motion {
        // The hips are what travels; a skeleton with no recognisable hips falls back to the
        // first joint, which is the root of every rig that has one.
        set.root_joint = target_profile
            .roles
            .get("hips")
            .and_then(|joint| skeleton.joint_index(joint))
            .or(Some(0));
    }
    set
}

/// Whether two skeletons are the same rig: the same joint names in the same order.
fn same_skeleton(a: &Skeleton, b: &Skeleton) -> bool {
    a.joints.len() == b.joints.len()
        && a.joints
            .iter()
            .zip(&b.joints)
            .all(|(x, y)| x.name == y.name)
}

// ----- The system ------------------------------------------------------------------------

/// What one entity's tick produced, carried out of the component so the animator, the morph
/// weights and the transform can be written without holding a borrow of the graph.
struct TickResult {
    entity: Entity,
    joints: Vec<JointPose>,
    morphs: Vec<f32>,
    root: RootMotion,
    root_motion: bool,
    ragdoll_weight: Option<f32>,
    events: Vec<AnimationEvent>,
}

/// Evaluates every animation graph for one fixed step and applies what it produced.
///
/// Runs at [`ANIMATION_GRAPHS`](crate::game::labels::ANIMATION_GRAPHS), after the fixed-step
/// animators have sampled and before the ragdolls are driven, so a ragdoll's motors track the
/// pose the graph decided on this step and a socket reads it after the read-back.
pub fn update_animation_graphs(world: &mut World) {
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &AnimationGraph)>()
        .map(|(entity, _)| entity)
        .collect();
    if entities.is_empty() {
        return;
    }
    // Entity order, so the events of two characters reach the queue in the same order however
    // the world stores them.
    entities.sort_unstable_by_key(|entity| entity.to_bits());
    let recording = crate::animators::recording(world);
    let mut traces = Vec::new();

    let mut results: Vec<TickResult> = Vec::with_capacity(entities.len());
    for &entity in &entities {
        let transform = world.get::<Transform>(entity).copied();
        let matrix = crate::characters::world_matrix(world, entity);
        let Some(graph) = world.get_mut::<AnimationGraph>(entity) else {
            continue;
        };
        graph.observe(transform.as_ref(), step);
        graph.state.record_debug = recording || graph.record_own;
        if let Err(error) = graph.tick(step, matrix)
            && !graph.reported
        {
            {
                graph.reported = true;
                ackee_core::log::error!(
                    graph = %graph.path,
                    "the animation graph stopped: {error}; the character holds its last pose",
                );
            }
        }
        results.push(TickResult {
            entity,
            joints: graph.pose.joints.clone(),
            morphs: graph.pose.morphs.clone(),
            root: graph.root,
            root_motion: graph.root_motion,
            ragdoll_weight: graph.ragdoll_weight,
            events: graph
                .events
                .iter()
                .map(|event| AnimationEvent {
                    entity,
                    clip: event.clip.to_string(),
                    name: event.name.clone(),
                })
                .collect(),
        });
        if recording && let Some(graph) = world.get::<AnimationGraph>(entity) {
            let name = world
                .get::<ackee_scene::Name>(entity)
                .map_or_else(String::new, |n| n.0.clone());
            let parameters = graph
                .parameters()
                .into_iter()
                .map(|(k, v)| (k, format!("{v:?}")))
                .collect();
            traces.push(crate::animators::character_trace(
                entity,
                &name,
                &graph.path,
                graph.debug(),
                parameters,
            ));
        }
    }
    if recording && let Some(debugger) = world.resource_mut::<crate::animators::AnimationDebugger>()
    {
        debugger.push(traces);
    }

    let mut fired: Vec<AnimationEvent> = Vec::new();
    for result in results {
        let entity = result.entity;
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.set_graph_pose(&result.joints);
            animator.always_sample = true;
        }
        if let Some(weights) = world.get_mut::<MorphWeights>(entity) {
            for (slot, value) in weights.weights.iter_mut().zip(&result.morphs) {
                *slot = *value;
            }
        }
        apply_ragdoll_weight(world, entity, result.ragdoll_weight);
        if result.root_motion {
            let warp = world
                .get::<AnimationGraph>(entity)
                .and_then(|graph| graph.warps.first().cloned());
            apply_root_motion(world, entity, result.root, step, warp.as_ref());
            if warp.is_some()
                && let Some(graph) = world.get_mut::<AnimationGraph>(entity)
                && let Some(first) = graph.warps.first_mut()
            {
                // Arrived: the tick that used the last of its time is its last.
                first.seconds -= step;
                if first.seconds <= step * 0.5 {
                    graph.warps.remove(0);
                }
            }
        }
        fired.extend(result.events);
    }
    publish_events(world, fired);
}

/// The graph's `Ragdoll Blend` weight as a request to go limp, or to come back.
///
/// The ragdoll owns its own blend -- it fades it, replicates it and a get-up drives it -- so
/// the weight is acted on when it crosses zero rather than written every tick, which would
/// send one mode command a step to every client.
fn apply_ragdoll_weight(world: &mut World, entity: Entity, weight: Option<f32>) {
    let Some(weight) = weight else {
        return;
    };
    let Some(ragdoll) = world.get_mut::<Ragdoll>(entity) else {
        return;
    };
    let limp = matches!(ragdoll.mode(), RagdollMode::Kinematic);
    if weight > 0.0 && limp {
        ragdoll.set_mode(RagdollMode::Powered, RAGDOLL_FADE);
    } else if weight <= 0.0 && !limp && !ragdoll.is_getting_up() {
        ragdoll.set_mode(RagdollMode::Kinematic, RAGDOLL_FADE);
    }
}

/// Moves the entity by the travel the clips took out of the pose.
///
/// A character with a controller is moved through it, so the walk still collides with walls
/// and climbs steps; one without is moved by its transform, which is what a cut-scene actor
/// wants. Either way the turn goes on the transform: `move_character` translates and nothing
/// else.
///
/// With a warp target (ABI 1.51), the travel is warped onto it first: the travel left is this
/// tick's continued at its pace for the warp's seconds left (at least this tick's), and
/// [`ackee_anim::extras::warp_step`] turns and scales the tick's travel by what turns that
/// onto the way left to the target, in the character's space. On the warp's last tick the
/// travel left is this tick's, so the step lands on the target.
fn apply_root_motion(
    world: &mut World,
    entity: Entity,
    root: RootMotion,
    step: f32,
    warp: Option<&WarpTarget>,
) {
    let Some(transform) = world.get::<Transform>(entity) else {
        return;
    };
    let facing = transform.rotation;
    let local = match warp {
        Some(warp) if step > 0.0 => {
            let ticks = (warp.seconds / step).max(1.0);
            let remaining = root.translation * ticks;
            let wanted = facing.inverse() * (warp.position - transform.translation);
            ackee_anim::extras::warp_step(root.translation, remaining, wanted)
        }
        _ => root.translation,
    };
    let travel = facing * local;
    let turn = root.rotation;
    if let Some(transform) = world.get_mut::<Transform>(entity) {
        transform.rotation = (transform.rotation * turn).normalize();
    }
    if world.get::<CharacterController>(entity).is_some() && world.resource::<Physics>().is_some() {
        world.resource_scope::<Physics, _>(|world, physics| {
            physics.move_character(world, entity, travel, step);
        });
    } else if let Some(transform) = world.get_mut::<Transform>(entity) {
        transform.translation += travel;
    }
}

/// Puts this tick's events in the queue and, where there is a script host, through the event
/// registry under [`ANIMATION_EVENTS`].
///
/// **Who that reaches.** The registry hands a published event to engine-side subscribers
/// (`ScriptHost::subscribe`) and to `ScriptHost::take_events`, which is what a game's own Rust
/// code, the editor and a recorder use. It does not reach a C++ or Rust module — a module's event
/// tables declare what it *emits* and it has no callback for receiving one — and it does not reach
/// a component graph, because a graph's `on.<Type>.<event>` node exists only for a component the
/// registry has a description of, and an animation event's name is the clip author's word rather
/// than anything a description could list. Gameplay in any of the three languages hears a notify
/// by polling [`animation_events`] instead, which is the same in all of them and the same on every
/// run.
fn publish_events(world: &mut World, events: Vec<AnimationEvent>) {
    if events.is_empty() {
        return;
    }
    if let Some(host) = world.resource_mut::<ackee_script_host::ScriptHost>() {
        host.publish(
            events
                .iter()
                .map(|event| ackee_script_host::ScriptEvent {
                    entity: event.entity,
                    component: ANIMATION_EVENTS.to_owned(),
                    name: event.name.clone(),
                    args: vec![ackee_reflect::PropertyValue::String(event.clip.clone())],
                })
                .collect(),
        );
    }
    if world.resource::<AnimationEvents>().is_none() {
        world.insert_resource(AnimationEvents::default());
    }
    if let Some(queue) = world.resource_mut::<AnimationEvents>() {
        queue.0.extend(events);
    }
}

// ----- The gameplay API ------------------------------------------------------------------

/// Sets a graph parameter by name. False for an entity with no graph, a name the graph has
/// not got, and a value of the wrong type.
pub fn set_parameter(world: &mut World, entity: Entity, name: &str, value: ParameterValue) -> bool {
    let Some(graph) = world.get_mut::<AnimationGraph>(entity) else {
        return false;
    };
    let program = graph.program.clone();
    graph
        .instance
        .set_variable(&program, name, &value.to_property())
        .is_ok()
}

/// A graph parameter by name.
pub fn parameter(world: &World, entity: Entity, name: &str) -> Option<ParameterValue> {
    let graph = world.get::<AnimationGraph>(entity)?;
    ParameterValue::from_value(graph.instance.variable(&graph.program, name)?)
}

/// Swaps the graph an entity plays, keeping its clips. The path is relative to the asset
/// directory, as every path in a scene is. False when the entity has no graph, or the new one
/// will not load or compile (which is logged); the entity then keeps the graph it had.
///
/// Parameters start at the new graph's defaults: the two graphs are different programs and a
/// name that happens to be in both may mean something else.
pub fn play_graph(world: &mut World, entity: Entity, path: &str) -> bool {
    let Some(graph) = world.get::<AnimationGraph>(entity) else {
        return false;
    };
    if graph.path == path {
        return true;
    }
    let full = graph.asset_root.join(path);
    let program = match cached_program(world, &full) {
        Ok(program) => program,
        Err(error) => {
            ackee_core::log::error!(%error, "cannot play an animation graph");
            return false;
        }
    };
    let Some(graph) = world.get_mut::<AnimationGraph>(entity) else {
        return false;
    };
    graph.instance = program.instantiate();
    graph.machines = Arc::new(machine_definitions(program.graph()));
    graph.program = program;
    graph.state = GraphState::default();
    graph.arena.clear();
    graph.machine_nodes.clear();
    graph.reported = false;
    graph.path = path.to_owned();
    true
}

/// Which state a machine of the entity's graph is in, by the name the graph gives the machine.
/// `None` until the machine has been reached by a tick.
pub fn current_state(world: &World, entity: Entity, machine: &str) -> Option<String> {
    world
        .get::<AnimationGraph>(entity)?
        .machine_state(machine)
        .map(ToOwned::to_owned)
}

/// A float curve's value as of the entity's graph's last tick (Phase 80a); `None` for an entity
/// with no graph and a curve no playing clip carries.
pub fn curve(world: &World, entity: Entity, name: &str) -> Option<f32> {
    world.get::<AnimationGraph>(entity)?.curve(name)
}

/// Whether a notify state is open on the entity's graph ([`AnimationGraph::notify_active`]).
pub fn notify_active(world: &World, entity: Entity, state: &str) -> bool {
    world
        .get::<AnimationGraph>(entity)
        .is_some_and(|graph| graph.notify_active(state))
}

/// Links one of the character file's layers on the entity's graph (Phase 80f).
pub fn link_layer(world: &mut World, entity: Entity, layer: &str) -> bool {
    world
        .get_mut::<AnimationGraph>(entity)
        .is_some_and(|graph| graph.link_layer(layer))
}

/// Unlinks a layer on the entity's graph.
pub fn unlink_layer(world: &mut World, entity: Entity, layer: &str) -> bool {
    world
        .get_mut::<AnimationGraph>(entity)
        .is_some_and(|graph| graph.unlink_layer(layer))
}

/// Warps the entity's root motion onto a target ([`AnimationGraph::set_warp_target`]).
pub fn set_warp_target(
    world: &mut World,
    entity: Entity,
    name: &str,
    position: ackee_core::math::Vec3,
    seconds: f32,
) -> bool {
    world
        .get_mut::<AnimationGraph>(entity)
        .is_some_and(|graph| graph.set_warp_target(name, position, seconds))
}

/// Stops one of the entity's warps.
pub fn clear_warp(world: &mut World, entity: Entity, name: &str) -> bool {
    world
        .get_mut::<AnimationGraph>(entity)
        .is_some_and(|graph| graph.clear_warp(name))
}

/// What the entity's graph's first motion-matching node chose on its last tick. The first ask
/// starts writing the entity's ticks down, so it answers from the next one.
pub fn match_choice(world: &mut World, entity: Entity) -> Option<MatchChoice> {
    let graph = world.get_mut::<AnimationGraph>(entity)?;
    graph.record_own = true;
    graph.match_choice()
}

/// A compiled graph from the cache, compiling it on the first ask.
pub(crate) fn cached_program(world: &mut World, path: &Path) -> Result<Arc<Program>, String> {
    if let Some(program) = crate::game::cached_animation_graph(world, path) {
        return Ok(program);
    }
    let program = Arc::new(compile_animation_graph(path)?);
    crate::game::cache_animation_graph(world, path, program.clone());
    Ok(program)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pose_node_in_the_table_has_a_host_behind_it() {
        for node in ackee_graph::animation_nodes() {
            let Some(native) = node.native else {
                continue;
            };
            assert!(
                HANDLED_NATIVES.contains(&native),
                "`{native}` is in the node table and nothing here answers to it",
            );
        }
        // And nothing here answers to a native the table does not have.
        for native in HANDLED_NATIVES {
            assert!(
                ackee_graph::animation_nodes()
                    .iter()
                    .any(|node| node.native == Some(native)),
                "`{native}` is handled here and is not a pose node",
            );
        }
    }

    #[test]
    fn a_machine_keeps_the_order_it_was_written_in() {
        use ackee_graph::{State, StateMachine, Transition};
        let mut graph = CompiledGraph::default();
        graph.state_machines.push(StateMachine {
            name: "Locomotion".into(),
            entry: "Move".into(),
            states: vec![
                State::new("Idle", "IdlePose"),
                State::new("Move", "MovePose"),
            ],
            transitions: vec![
                Transition {
                    from: "Idle".into(),
                    to: "Nowhere".into(),
                    condition: String::new(),
                    duration: 0.1,
                    priority: 0,
                    automatic: false,
                    blend: ackee_graph::TransitionBlend::CrossFade,
                },
                Transition {
                    from: "Idle".into(),
                    to: "Move".into(),
                    condition: "IsMoving".into(),
                    duration: 0.2,
                    priority: 0,
                    automatic: false,
                    blend: ackee_graph::TransitionBlend::Inertialize,
                },
            ],
        });
        let machines = machine_definitions(&graph);
        let def = &machines["Locomotion"];
        assert_eq!(def.states, ["Idle", "Move"]);
        assert_eq!(def.entry, 1);
        // The transition to a state that is not there keeps its place, so the second
        // transition's condition is still the second one the graph passes.
        assert_eq!(def.transitions.len(), 2);
        assert_eq!(def.transitions[0].to, usize::MAX);
        assert_eq!((def.transitions[1].from, def.transitions[1].to), (0, 1));
        // And says how each blends.
        assert_eq!(def.transitions[0].blend, TransitionBlend::CrossFade);
        assert_eq!(def.transitions[1].blend, TransitionBlend::Inertialize);
    }
}
