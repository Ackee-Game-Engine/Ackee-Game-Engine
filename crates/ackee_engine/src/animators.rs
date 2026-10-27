//! The engine's side of Phase 80, the Animator's Desk: what a character file says about its
//! clips beyond their keys, and the animation debugger's record of a run.
//!
//! **Authoring (80a, 80b, 80c, 80f).** [`AnimatorAssets`] is what a character loads besides
//! its graph: the chain map its foreign clip libraries are retargeted by, the motion-matching
//! databases and chooser tables its graph's Motion Match Database nodes name, its corrective
//! shapes and its linked layers. [`author_clip_set`] puts the file's notify states and float
//! curves on the clip set, and [`mirrored_clips`] makes the mirrored copies the databases ask
//! for. A character that names none of these loads exactly as before.
//!
//! **The debugger (80e).** With an [`AnimationDebugger`] recording in the world (the editor's
//! Animation panel, an MCP call, or the player's `--anim-trace`),
//! [`crate::animation_graph::update_animation_graphs`] has every graph write down each tick
//! -- the clips it sampled and their weights, each machine's state and blend, each
//! motion-matching node's choice and the candidates it weighed, the notifies and events it
//! fired, its curves and its parameters -- and keeps the last [`DEBUG_FRAMES`] ticks, which a
//! replay run writes to a file the editor scrubs. Recording reads the graphs and changes
//! nothing they do.

use std::collections::{BTreeMap, VecDeque};
use std::path::Path;

use ackee_anim::graph::{AnimDebug, ClipOwner};
use ackee_anim::motion_assets::{CHOOSER_SUFFIX, ChooserTable, MotionDatabaseAsset};
use ackee_anim::{
    ChainMap, ClipSet, CorrectiveShape, Curve, CurveKey, FloatCurve, NotifyState, TangentMode,
};
use ackee_asset::animation::{AnimationClip, Skeleton};
use ackee_ecs::{Entity, World};
use ackee_scene::character::{CharacterAsset, CurveTangent};
use serde::{Deserialize, Serialize};

/// What a character loads for its clips besides the graph (Phase 80).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AnimatorAssets {
    /// The chain map foreign clip libraries are retargeted by.
    pub chain_map: Option<ChainMap>,
    /// Motion-matching databases by the path the character names them by.
    pub databases: BTreeMap<String, MotionDatabaseAsset>,
    /// Chooser tables by path.
    pub choosers: BTreeMap<String, ChooserTable>,
    pub correctives: Vec<CorrectiveShape>,
    /// Linked layers by name: each clip and the clip that plays instead.
    pub layers: BTreeMap<String, BTreeMap<String, String>>,
}

impl AnimatorAssets {
    /// Whether the character asked for none of it.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// Reads what `asset` names for Phase 80 from under `root`. A file that will not load is
/// reported and left out, as a rig or a retarget profile that will not load is.
pub fn load_animator_assets(asset: &CharacterAsset, root: &Path) -> AnimatorAssets {
    let read = |file: &str| -> Result<String, String> {
        ackee_vfs::read_to_string(root.join(file)).map_err(|e| format!("`{file}`: {e}"))
    };
    let mut out = AnimatorAssets::default();
    if let Some(file) = &asset.chain_map {
        match read(file).and_then(|text| ChainMap::parse(&text, Path::new(file))) {
            Ok(map) => out.chain_map = Some(map),
            Err(error) => ackee_core::log::error!(%error, "cannot load a chain map"),
        }
    }
    for file in &asset.motion_databases {
        let loaded = read(file).and_then(|text| {
            if file.ends_with(CHOOSER_SUFFIX) {
                ChooserTable::parse(&text, Path::new(file)).map(|t| {
                    out.choosers.insert(file.clone(), t);
                })
            } else {
                MotionDatabaseAsset::parse(&text, Path::new(file)).map(|d| {
                    out.databases.insert(file.clone(), d);
                })
            }
        });
        if let Err(error) = loaded {
            ackee_core::log::error!(%error, "cannot load a motion-matching database");
        }
    }
    out.correctives = asset
        .correctives
        .iter()
        .map(|c| CorrectiveShape {
            morph: c.morph.clone(),
            joint: c.joint.clone(),
            pose: c.pose,
            radius: c.radius,
        })
        .collect();
    out.layers = asset.layers.clone();
    out
}

fn tangent(mode: CurveTangent) -> TangentMode {
    match mode {
        CurveTangent::Auto => TangentMode::Auto,
        CurveTangent::Flat => TangentMode::Flat,
        CurveTangent::Linear => TangentMode::Linear,
        CurveTangent::Step => TangentMode::Step,
        CurveTangent::Free => TangentMode::Free,
    }
}

/// A character file's curve as the evaluator's.
pub fn clip_curve(desc: &ackee_scene::character::ClipCurveDesc) -> FloatCurve {
    FloatCurve {
        name: desc.name.clone(),
        keys: Curve::new(
            desc.keys
                .iter()
                .map(|k| CurveKey {
                    time: k.time,
                    value: k.value,
                    mode: tangent(k.mode),
                    in_tangent: k.in_tangent,
                    out_tangent: k.out_tangent,
                })
                .collect(),
        ),
    }
}

/// Puts the character file's notify states and float curves on its clip set.
pub fn author_clip_set(set: &mut ClipSet, asset: &CharacterAsset) {
    for (clip, states) in &asset.notify_states {
        set.set_notify_states(
            clip,
            states
                .iter()
                .map(|s| NotifyState::new(&s.name, s.begin, s.end))
                .collect(),
        );
    }
    for (clip, curves) in &asset.curves {
        set.set_curves(clip, curves.iter().map(clip_curve).collect());
    }
}

/// The mirrored copies the databases ask for, of clips in `clips`, in database order; a copy
/// already there (or of a clip that is not) is left out.
pub fn mirrored_clips(
    skeleton: &Skeleton,
    clips: &[AnimationClip],
    assets: &AnimatorAssets,
) -> Vec<AnimationClip> {
    let mut out: Vec<AnimationClip> = Vec::new();
    for database in assets.databases.values() {
        for (original, mirror) in database.mirrors() {
            let exists = |name: &str| {
                clips.iter().any(|c| c.name == name) || out.iter().any(|c| c.name == name)
            };
            if exists(&mirror) {
                continue;
            }
            if let Some(clip) = clips.iter().find(|c| c.name == original) {
                out.push(ackee_anim::mirror::mirror_clip(
                    skeleton,
                    clip,
                    database.rate.max(30.0),
                    &mirror,
                ));
            }
        }
    }
    out
}

// ----- The animation debugger (Phase 80e) ---------------------------------------------

/// How many ticks the debugger keeps: a minute at 60 Hz.
pub const DEBUG_FRAMES: usize = 3_600;

/// One character on one tick, as the debugger shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CharacterTrace {
    pub entity: u64,
    pub name: String,
    pub graph: String,
    /// Each clip sampled: what played it, the clip, its time and how much of it shows.
    pub clips: Vec<ClipTrace>,
    pub machines: Vec<MachineTrace>,
    pub matches: Vec<MatchTrace>,
    /// What fired, as `clip/name`.
    pub events: Vec<String>,
    pub curves: BTreeMap<String, f32>,
    /// The graph's parameters, as text.
    pub parameters: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipTrace {
    /// `clip 3`, `blend space 4 #1`, `montage 2`, `motion match 7`.
    pub owner: String,
    pub clip: String,
    pub time: f32,
    pub weight: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MachineTrace {
    pub machine: String,
    pub state: String,
    pub time_in_state: f32,
    pub weights: Vec<(String, f32)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatchTrace {
    pub node: u32,
    pub clip: String,
    pub time: f32,
    pub searched: bool,
    pub switched: bool,
    /// The cheapest candidates of the search: clip, time, cost and the cost by channel.
    pub candidates: Vec<CandidateTrace>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateTrace {
    pub clip: String,
    pub time: f32,
    pub cost: f32,
    pub channels: [f32; 6],
}

/// One tick of the run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnimFrame {
    /// Fixed ticks since recording began, from 1.
    pub tick: u64,
    pub characters: Vec<CharacterTrace>,
}

/// The debugger's record, kept in the world while something wants it.
#[derive(Debug, Clone, Default)]
pub struct AnimationDebugger {
    pub recording: bool,
    pub frames: VecDeque<AnimFrame>,
    ticks: u64,
}

impl AnimationDebugger {
    /// The first and last ticks held.
    pub fn range(&self) -> Option<(u64, u64)> {
        Some((self.frames.front()?.tick, self.frames.back()?.tick))
    }

    /// The tick asked for, or the last held before it.
    pub fn frame(&self, tick: u64) -> Option<&AnimFrame> {
        let index = self.frames.partition_point(|f| f.tick <= tick);
        index.checked_sub(1).and_then(|i| self.frames.get(i))
    }

    pub fn latest(&self) -> Option<&AnimFrame> {
        self.frames.back()
    }

    /// Adds a tick, forgetting the oldest past [`DEBUG_FRAMES`].
    pub fn push(&mut self, characters: Vec<CharacterTrace>) {
        self.ticks += 1;
        self.frames.push_back(AnimFrame {
            tick: self.ticks,
            characters,
        });
        while self.frames.len() > DEBUG_FRAMES {
            self.frames.pop_front();
        }
    }
}

/// Starts or stops recording; starting puts a debugger in the world if there is none.
pub fn set_recording(world: &mut World, on: bool) {
    match world.resource_mut::<AnimationDebugger>() {
        Some(debugger) => debugger.recording = on,
        None if on => {
            world.insert_resource(AnimationDebugger {
                recording: true,
                ..Default::default()
            });
        }
        None => {}
    }
}

/// Whether a debugger is recording.
pub fn recording(world: &World) -> bool {
    world
        .resource::<AnimationDebugger>()
        .is_some_and(|d| d.recording)
}

fn owner_label(owner: ClipOwner) -> String {
    match owner {
        ClipOwner::Clip(node) => format!("clip {node}"),
        ClipOwner::BlendSpace(node, index) => format!("blend space {node} #{index}"),
        ClipOwner::Montage(id) => format!("montage {id}"),
        ClipOwner::MotionMatch(node) => format!("motion match {node}"),
    }
}

/// One graph's tick as the debugger keeps it.
pub fn character_trace(
    entity: Entity,
    name: &str,
    graph: &str,
    debug: &AnimDebug,
    parameters: BTreeMap<String, String>,
) -> CharacterTrace {
    CharacterTrace {
        entity: entity.to_bits(),
        name: name.to_owned(),
        graph: graph.to_owned(),
        clips: debug
            .clips
            .iter()
            .map(|c| ClipTrace {
                owner: owner_label(c.owner),
                clip: c.clip.to_string(),
                time: c.time,
                weight: c.weight,
            })
            .collect(),
        machines: debug
            .machines
            .iter()
            .map(|m| MachineTrace {
                machine: m.machine.to_string(),
                state: m.state.clone(),
                time_in_state: m.time_in_state,
                weights: m.weights.clone(),
            })
            .collect(),
        matches: debug
            .matches
            .iter()
            .map(|m| MatchTrace {
                node: m.node,
                clip: m.clip.clone(),
                time: m.time,
                searched: m.searched,
                switched: m.switched,
                candidates: m
                    .candidates
                    .iter()
                    .zip(&m.candidate_clips)
                    .map(|(c, clip)| CandidateTrace {
                        clip: clip.clone(),
                        time: c.time,
                        cost: c.cost,
                        channels: c.channels,
                    })
                    .collect(),
            })
            .collect(),
        events: debug
            .events
            .iter()
            .map(|e| format!("{}/{}", e.clip, e.name))
            .collect(),
        curves: debug.curves.clone(),
        parameters,
    }
}

/// The debugger's frames as a trace file (JSON, a frame a line, so a long run streams).
pub fn trace_text(debugger: &AnimationDebugger) -> String {
    let mut out = String::new();
    for frame in &debugger.frames {
        out.push_str(&serde_json::to_string(frame).expect("frames always serialize"));
        out.push('\n');
    }
    out
}

/// Writes the debugger's frames to `path`.
pub fn write_trace(world: &World, path: &Path) -> Result<usize, String> {
    let debugger = world
        .resource::<AnimationDebugger>()
        .ok_or("the animation debugger never recorded")?;
    std::fs::write(path, trace_text(debugger))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(debugger.frames.len())
}

/// Reads a trace file back into a debugger that is not recording: what the editor scrubs.
pub fn load_trace(path: &Path) -> Result<AnimationDebugger, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    parse_trace(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// [`load_trace`] from text.
pub fn parse_trace(text: &str) -> Result<AnimationDebugger, String> {
    let mut debugger = AnimationDebugger::default();
    for (number, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let frame: AnimFrame =
            serde_json::from_str(line).map_err(|e| format!("line {}: {e}", number + 1))?;
        debugger.ticks = frame.tick;
        debugger.frames.push_back(frame);
    }
    Ok(debugger)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_debugger_keeps_its_frames_in_order_and_round_trips_as_a_trace() {
        let mut debugger = AnimationDebugger::default();
        for i in 0..3 {
            debugger.push(vec![CharacterTrace {
                entity: 7,
                name: "Hero".into(),
                graph: "hero.animgraph.ron".into(),
                clips: vec![ClipTrace {
                    owner: "clip 2".into(),
                    clip: "Walk".into(),
                    time: i as f32 * 0.1,
                    weight: 1.0,
                }],
                machines: Vec::new(),
                matches: Vec::new(),
                events: vec!["Walk/Hit:tick".into()],
                curves: BTreeMap::new(),
                parameters: BTreeMap::new(),
            }]);
        }
        assert_eq!(debugger.range(), Some((1, 3)));
        assert_eq!(debugger.frame(2).unwrap().tick, 2);
        assert_eq!(debugger.frame(99).unwrap().tick, 3);
        assert!(debugger.frame(0).is_none());
        let back = parse_trace(&trace_text(&debugger)).unwrap();
        assert_eq!(back.frames, debugger.frames);
        assert!(parse_trace("{nope").unwrap_err().starts_with("line 1"));
    }
}
