//! Faces on entities: a recorded performance, a manual override, and the blinking a character
//! does when nothing is playing.
//!
//! A [`FacePlayer`] holds the character's [`ResolvedFaceMap`] -- its `*.facemap.ron` against
//! the model's morph target names, or the identity map that drives each ARKit shape by its own
//! name -- and whatever is currently driving it. [`update_faces`] runs in `FixedUpdate` after
//! the animation graphs, and writes, in this order:
//!
//! 1. the performance's weights (or the procedural blink, when none is playing) through the
//!    face map into the entity's [`MorphWeights`], over what the graph put there;
//! 2. the manual weights [`face_set_weight`] has set, over those;
//! 3. the head, jaw and eye rotations the performance carries, layered on the pose the graph
//!    produced rather than replacing it, so a character nodding while it talks keeps both.
//!
//! **Why not a pose node.** A face could be a pin on the graph, and it is deliberately not:
//! the face has to win over whatever the graph decided for the shapes it drives (a performance
//! is a recording of a person, not one input among several), and everything it does is a layer
//! over a finished pose. A node would put it inside the blend tree, where a cross-fade between
//! two states would cross-fade the speech as well. If a later milestone needs the face *inside*
//! the tree -- a state machine that picks between performances -- that is an `anim.face` node
//! feeding the same code, and this layer stays for everything else.
//!
//! **Determinism.** The performance is advanced by the fixed step alone; blinking is a
//! deterministic function of a per-entity seed and a tick counter, and the seed comes from the
//! entity's [`SceneId`] where it has one, which is stable across runs, machines and thread
//! counts in a way an entity index is not.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_anim::face::{FaceFrame, FaceMap, FacePerformance, ResolvedFaceMap};
use ackee_asset::animation::JointPose;
use ackee_asset::face::{ARKIT_SHAPES, arkit_index as arkit_index_of};
use ackee_core::FixedTime;
use ackee_core::math::{Quat, Vec3};
use ackee_ecs::{Component, Entity, World};
use ackee_render::MorphWeights;
use ackee_render::animation::Animator;
use ackee_scene::SceneId;

/// The fifty-two ARKit shapes a frame carries.
pub const SHAPE_COUNT: usize = ARKIT_SHAPES.len();

/// How often a face is put on the wire, in hertz. A face is a slow thing next to a body: at
/// fifteen a word still lands on the right frame, and the weights are six bits each, so a
/// talking character costs about six hundred bytes a second.
pub const FACE_WIRE_RATE: f32 = 15.0;

/// The shortest and longest gap between blinks, seconds.
const BLINK_GAP: (f32, f32) = (2.0, 6.0);
/// How long a blink takes, seconds.
const BLINK_LENGTH: f32 = 0.12;

/// Which joints of the skeleton the face turns.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FaceJoints {
    pub head: Option<usize>,
    pub jaw: Option<usize>,
    pub left_eye: Option<usize>,
    pub right_eye: Option<usize>,
}

impl FaceJoints {
    fn is_empty(&self) -> bool {
        self.head.is_none()
            && self.jaw.is_none()
            && self.left_eye.is_none()
            && self.right_eye.is_none()
    }
}

/// A performance playing on an entity.
#[derive(Debug, Clone)]
struct Playing {
    performance: Arc<FacePerformance>,
    path: String,
    time: f32,
    looping: bool,
}

/// The face of one character.
#[derive(Debug)]
pub struct FacePlayer {
    map: ResolvedFaceMap,
    joints: FaceJoints,
    /// The asset directory, so [`face_play_performance`] can find a file later.
    asset_root: PathBuf,
    playing: Option<Playing>,
    /// Weights gameplay has set by hand, by ARKit shape index. They win over everything.
    manual: BTreeMap<usize, f32>,
    /// Ticks since the entity was born, which is what the blink clock counts.
    ticks: u64,
    /// The per-entity seed the blinks come from.
    seed: u64,
    /// Whether blinking happens when nothing is playing.
    pub blinking: bool,
    /// How much of the face the performance drives, for fading one in.
    pub strength: f32,
    /// The last frame applied, for the replication source to read.
    frame: FaceFrame,
    /// The weights as they go on the wire: snapped to the six-bit grid `encode_weights` uses
    /// and refreshed [`FACE_WIRE_RATE`] times a second. Holding the value between refreshes is
    /// what makes the field change at that rate, and replication sends fields when they change
    /// -- there is no per-source rate to ask for.
    wire: [f32; SHAPE_COUNT],
    /// Weights a server sent, which stand in for everything a client would have played itself.
    remote: Option<[f32; SHAPE_COUNT]>,
}

impl Component for FacePlayer {}

impl FacePlayer {
    pub fn new(map: ResolvedFaceMap, joints: FaceJoints, asset_root: impl Into<PathBuf>) -> Self {
        Self {
            map,
            joints,
            asset_root: asset_root.into(),
            playing: None,
            manual: BTreeMap::new(),
            ticks: 0,
            seed: 0,
            blinking: true,
            strength: 1.0,
            frame: FaceFrame::default(),
            wire: [0.0; SHAPE_COUNT],
            remote: None,
        }
    }

    /// The seed the blink clock runs from. Taken from the entity's scene id, which two runs of
    /// the same scene agree on; an entity with none keeps zero, and blinks in step with the
    /// other entities that have none, which is what determinism costs here.
    pub fn set_seed(&mut self, seed: u64) {
        self.seed = seed;
    }

    /// The weights the face last wrote, in ARKit order.
    pub fn weights(&self) -> [f32; SHAPE_COUNT] {
        self.frame.weights
    }

    /// The weights as they go on the wire: the last refresh, on the six-bit grid.
    pub fn wire_weights(&self) -> [f32; SHAPE_COUNT] {
        self.wire
    }

    /// Takes the weights a server sent. They stand in for the performance and the blinking
    /// until [`FacePlayer::clear_remote_weights`], because a client that evaluated its own face
    /// would not be showing the one the server is talking with.
    pub fn set_remote_weights(&mut self, weights: [f32; SHAPE_COUNT]) {
        self.remote = Some(weights);
    }

    pub fn clear_remote_weights(&mut self) {
        self.remote = None;
    }

    /// The performance playing, if one is.
    pub fn performance(&self) -> Option<&str> {
        self.playing.as_ref().map(|p| p.path.as_str())
    }

    /// The face this tick: the performance where one is playing, else a blink.
    fn advance(&mut self, step: f32) -> FaceFrame {
        self.ticks += 1;
        if let Some(remote) = self.remote {
            let mut frame = FaceFrame {
                weights: remote,
                ..FaceFrame::default()
            };
            for (&shape, &weight) in &self.manual {
                if let Some(slot) = frame.weights.get_mut(shape) {
                    *slot = weight;
                }
            }
            self.frame = frame;
            return frame;
        }
        let mut frame = match &mut self.playing {
            Some(playing) => {
                playing.time += step;
                let duration = playing.performance.duration();
                if playing.time > duration {
                    if playing.looping && duration > 0.0 {
                        playing.time = playing.time.rem_euclid(duration);
                    } else {
                        playing.time = duration;
                    }
                }
                playing.performance.sample(playing.time)
            }
            None if self.blinking => blink_frame(self.seed, self.ticks, step),
            None => FaceFrame::default(),
        };
        for (&shape, &weight) in &self.manual {
            if let Some(slot) = frame.weights.get_mut(shape) {
                *slot = weight;
            }
        }
        self.frame = frame;
        // Snapped through the wire encoding, so what a client is told is exactly what a server
        // is showing rather than a rounding of it, and held between refreshes so the field only
        // changes `FACE_WIRE_RATE` times a second.
        let interval = if step > 0.0 {
            (1.0 / (FACE_WIRE_RATE * step)).round().max(1.0) as u64
        } else {
            1
        };
        if self.ticks.is_multiple_of(interval) {
            self.wire =
                ackee_anim::face::decode_weights(&ackee_anim::face::encode_weights(&frame.weights));
        }
        frame
    }
}

/// Where a blink is at, from a seed and a tick count alone.
///
/// The gap between blinks is drawn from the seed and the number of blinks so far, so the whole
/// sequence is a function of the seed: two runs of a scene blink identically, and two
/// characters in a crowd do not blink together.
fn blink_frame(seed: u64, ticks: u64, step: f32) -> FaceFrame {
    let mut frame = FaceFrame::default();
    if step <= 0.0 {
        return frame;
    }
    let now = ticks as f32 * step;
    // Walk the blinks from the start until the one that covers `now`. A minute of them is
    // twenty iterations, and the cost is the same every tick, which a replay needs.
    let mut at = 0.0f32;
    let mut index: u64 = 0;
    loop {
        let gap = BLINK_GAP.0 + hash_unit(seed, index) * (BLINK_GAP.1 - BLINK_GAP.0);
        if at + gap + BLINK_LENGTH > now {
            let into = now - (at + gap);
            if into >= 0.0 {
                // Closed and open again over `BLINK_LENGTH`, quickest in the middle.
                let t = (into / BLINK_LENGTH).clamp(0.0, 1.0);
                let closed = 1.0 - (2.0 * t - 1.0).abs();
                let eased = closed * closed * (3.0 - 2.0 * closed);
                for name in ["eyeBlinkLeft", "eyeBlinkRight"] {
                    if let Some(shape) = arkit_index_of(name) {
                        frame.weights[shape] = eased;
                    }
                }
            }
            return frame;
        }
        at += gap + BLINK_LENGTH;
        index += 1;
        // A guard, not a limit anyone reaches: a character alive for a day is fifteen
        // thousand blinks, and the loop is a multiply and a compare.
        if index > 1_000_000 {
            return frame;
        }
    }
}

/// A number in `[0, 1)` from a seed and a counter, by the same integer mix the engine's other
/// seeded noise uses: no state, the same answer everywhere.
fn hash_unit(seed: u64, index: u64) -> f32 {
    let mut x = seed
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(index.wrapping_mul(0xbf58_476d_1ce4_e5b9));
    x ^= x >> 30;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    (x >> 40) as f32 / (1u64 << 24) as f32
}

// ----- The gameplay API ------------------------------------------------------------------

/// Holds one ARKit shape at `weight`, over whatever is playing. A negative weight releases it.
/// False for an entity with no face, and for a name that is not one of the fifty-two.
pub fn face_set_weight(world: &mut World, entity: Entity, arkit_name: &str, weight: f32) -> bool {
    let Some(shape) = arkit_index_of(arkit_name) else {
        return false;
    };
    let Some(face) = world.get_mut::<FacePlayer>(entity) else {
        return false;
    };
    if weight < 0.0 {
        face.manual.remove(&shape);
    } else {
        face.manual.insert(shape, weight.clamp(0.0, 1.0));
    }
    true
}

/// Plays a `*.facecap.ron` on an entity from its start. The path is relative to the asset
/// directory. False for an entity with no face, and for a file that will not load (which is
/// logged); the face then keeps doing what it was doing.
pub fn face_play_performance(world: &mut World, entity: Entity, path: &str, looping: bool) -> bool {
    let Some(face) = world.get::<FacePlayer>(entity) else {
        return false;
    };
    let full = face.asset_root.join(path);
    let performance = match cached_performance(world, &full) {
        Ok(performance) => performance,
        Err(error) => {
            ackee_core::log::error!(%error, "cannot play a facial performance");
            return false;
        }
    };
    let Some(face) = world.get_mut::<FacePlayer>(entity) else {
        return false;
    };
    face.playing = Some(Playing {
        performance,
        path: path.to_owned(),
        time: 0.0,
        looping,
    });
    true
}

/// Stops whatever is playing; the face falls back to blinking. False without a face.
pub fn face_stop(world: &mut World, entity: Entity) -> bool {
    match world.get_mut::<FacePlayer>(entity) {
        Some(face) => {
            face.playing = None;
            true
        }
        None => false,
    }
}

/// Loads a performance, sharing it with every entity playing the same file.
pub(crate) fn cached_performance(
    world: &mut World,
    path: &Path,
) -> Result<Arc<FacePerformance>, String> {
    if let Some(performance) = crate::game::cached_face_performance(world, path) {
        return Ok(performance);
    }
    let text = ackee_vfs::read_to_string(path)
        .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
    let performance = Arc::new(FacePerformance::parse(&text, path)?);
    crate::game::cache_face_performance(world, path, performance.clone());
    Ok(performance)
}

/// The face map a character asks for, resolved against its model's morph target names: its
/// `*.facemap.ron`, else the identity map, which drives the morph target named after each
/// ARKit shape.
pub fn resolve_face_map(file: Option<&Path>, morph_names: &[String]) -> ResolvedFaceMap {
    let map = match file {
        Some(path) => match ackee_vfs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|text| FaceMap::parse(&text, path))
        {
            Ok(map) => map,
            Err(error) => {
                ackee_core::log::error!(%error, "cannot load a face map; the face plays by name");
                FaceMap::default()
            }
        },
        None => FaceMap::default(),
    };
    map.resolve(morph_names)
}

// ----- The system ------------------------------------------------------------------------

/// What one entity's face produced, carried out so the morph weights and the pose can be
/// written without holding a borrow of the player.
struct FaceResult {
    entity: Entity,
    frame: FaceFrame,
    joints: FaceJoints,
    strength: f32,
}

/// Advances every face by one fixed step and writes what it produced.
///
/// Runs at [`FACES`](crate::game::labels::FACES): after the animation graphs, so the face wins
/// over the graph for the shapes it drives, and before the rigs, so a look-at that gameplay has
/// set has the last word on where the head is pointing.
pub fn update_faces(world: &mut World) {
    let step = world
        .resource::<FixedTime>()
        .map_or(0.0, FixedTime::step_secs);
    let mut entities: Vec<Entity> = world
        .query_ref::<(Entity, &FacePlayer)>()
        .map(|(entity, _)| entity)
        .collect();
    if entities.is_empty() {
        return;
    }
    entities.sort_unstable_by_key(|entity| entity.to_bits());

    let mut results: Vec<FaceResult> = Vec::with_capacity(entities.len());
    for &entity in &entities {
        let scene_id = world.get::<SceneId>(entity).map(|id| id.0);
        let Some(face) = world.get_mut::<FacePlayer>(entity) else {
            continue;
        };
        if let Some(id) = scene_id {
            face.seed = id;
        }
        let frame = face.advance(step);
        results.push(FaceResult {
            entity,
            frame,
            joints: face.joints,
            strength: face.strength,
        });
    }

    for result in results {
        apply_weights(world, result.entity, &result.frame, result.strength);
        if !result.joints.is_empty() {
            apply_joints(world, result.entity, &result.frame, result.joints);
        }
    }
}

/// Writes a frame's shapes into the entity's morph weights through its face map.
fn apply_weights(world: &mut World, entity: Entity, frame: &FaceFrame, strength: f32) {
    let Some(face) = world.get::<FacePlayer>(entity) else {
        return;
    };
    // Cloned because the map and the weights live on the same entity and the apply needs both;
    // it is a handful of small vectors and it happens once a tick per face.
    let map = face.map.clone();
    let Some(weights) = world.get_mut::<MorphWeights>(entity) else {
        return;
    };
    map.apply(
        &frame.weights,
        &mut weights.weights,
        strength.clamp(0.0, 1.0),
    );
}

/// Layers the head, jaw and eye rotations the performance carries onto the pose the graph
/// produced. Additive, not a replacement: the rotations are relative to the joint's rest, so a
/// character that is already turning its head turns it a little further.
fn apply_joints(world: &mut World, entity: Entity, frame: &FaceFrame, joints: FaceJoints) {
    let Some(animator) = world.get_mut::<Animator>(entity) else {
        return;
    };
    let mut pose: Vec<JointPose> = animator.posed().to_vec();
    let turn = |pose: &mut Vec<JointPose>, joint: Option<usize>, rotation: Quat| {
        if rotation.abs_diff_eq(Quat::IDENTITY, 1e-6) {
            return;
        }
        if let Some(slot) = joint.and_then(|index| pose.get_mut(index)) {
            slot.rotation = (slot.rotation * rotation).normalize();
        }
    };
    turn(&mut pose, joints.head, frame.head);
    turn(&mut pose, joints.left_eye, frame.left_eye);
    turn(&mut pose, joints.right_eye, frame.right_eye);
    // The jaw follows `jawOpen` rather than a recorded rotation: a capture gives the shape, and
    // a rig whose jaw is a joint has to be told to open it.
    if let (Some(jaw), Some(shape)) = (joints.jaw, arkit_index_of("jawOpen")) {
        let open = frame.weights[shape].clamp(0.0, 1.0);
        if open > 0.0
            && let Some(slot) = pose.get_mut(jaw)
        {
            let angle = open * 0.45;
            slot.rotation = (slot.rotation * Quat::from_axis_angle(Vec3::X, angle)).normalize();
        }
    }
    // A correction over this step's animation, so the turns do not stack step after step.
    animator.set_corrected_pose(&pose);
    animator.always_sample = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blinking_repeats_exactly_and_two_characters_do_not_blink_together() {
        let step = 1.0 / 60.0;
        let run = |seed: u64| -> Vec<f32> {
            let shape = arkit_index_of("eyeBlinkLeft").unwrap();
            (1..=600)
                .map(|tick| blink_frame(seed, tick, step).weights[shape])
                .collect()
        };
        let first = run(7);
        assert_eq!(first, run(7), "the same seed is the same sequence");
        assert!(
            first.iter().any(|&w| w > 0.9),
            "the eyes close at least once"
        );
        assert_ne!(first, run(8), "another character blinks on its own clock");
    }

    #[test]
    fn a_blink_closes_and_opens_again() {
        let step = 1.0 / 240.0;
        let shape = arkit_index_of("eyeBlinkRight").unwrap();
        let weights: Vec<f32> = (1..=4000)
            .map(|tick| blink_frame(3, tick, step).weights[shape])
            .collect();
        let peak = weights.iter().copied().fold(0.0f32, f32::max);
        assert!(peak > 0.95, "closed to {peak}");
        assert_eq!(weights.first().copied(), Some(0.0), "open to begin with");
        assert!(weights.iter().filter(|&&w| w > 0.0).count() < weights.len() / 2);
    }
}
