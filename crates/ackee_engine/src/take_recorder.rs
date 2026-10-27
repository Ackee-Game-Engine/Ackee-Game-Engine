//! The take recorder (Phase 81d): gameplay recorded straight into a sequence's tracks.
//!
//! While it records, the recorder keeps, at the end of every fixed tick, where each target
//! entity is (its `Transform`'s translation, rotation and scale) and which camera the frame is
//! drawn from. [`TakeRecorder::sequence`] turns that into a `*.sequence.ron`: a property track
//! for each part of a transform that moved, keyed on every tick, and a camera cut wherever the
//! active camera changed.
//!
//! **It plays back exactly.** A key's time is the recorder's clock -- the fixed step added up
//! tick by tick, the very `f32` sum a playing sequence keeps -- so on each tick the sequence
//! lands on a key, and a time on a key reads the key itself, bit for bit
//! ([`crate::property_animation::evaluate`]). Where nothing else moves the entity during
//! playback (its gameplay and its body are off), each tick it is where it was when recorded.
//! Recording from a replay (`ackee run --simulate --replay r.ron --record-take t.sequence.ron`)
//! makes the gameplay itself exact, so the take is the run.

use std::collections::BTreeMap;

use ackee_core::FixedTime;
use ackee_ecs::{Entity, World};
use ackee_render::Camera;
use ackee_scene::format::{CameraCut, PropertyKey, PropertyLiteral, PropertyTrack, SequenceDesc};
use ackee_scene::{Name, Transform, hierarchy};

/// One target's transform, tick by tick.
#[derive(Debug, Clone, Default, PartialEq)]
struct Recorded {
    translation: Vec<(f32, [f32; 3])>,
    rotation: Vec<(f32, [f32; 4])>,
    scale: Vec<(f32, [f32; 3])>,
}

/// The recorder: what it records and what it has. A world resource while recording.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TakeRecorder {
    /// The entities recorded, by path; `None` records every named top-level entity.
    pub targets: Option<Vec<String>>,
    /// Seconds since recording began, as a sequence's clock adds them up.
    pub time: f32,
    /// Ticks recorded.
    pub ticks: u64,
    recorded: BTreeMap<String, Recorded>,
    cuts: Vec<(f32, String)>,
    camera: Option<String>,
}

impl TakeRecorder {
    /// A recorder for these targets (by path), or every named top-level entity.
    pub fn new(targets: Option<Vec<String>>) -> Self {
        Self {
            targets,
            ..Self::default()
        }
    }

    /// The take as a sequence: a track for each translation, rotation and scale that moved,
    /// keyed every tick, and the camera's cuts. `stop: Keep`, so it leaves the world as it
    /// ends.
    pub fn sequence(&self) -> SequenceDesc {
        let mut desc = SequenceDesc::default();
        let vector = |v: &[f32]| PropertyLiteral::Vector(v.iter().map(|&x| f64::from(x)).collect());
        for (path, recorded) in &self.recorded {
            let mut track = |field: &str, keys: Vec<(f32, Vec<f32>)>| {
                // A part that never moved is left to the entity.
                if keys.windows(2).all(|w| w[0].1 == w[1].1) {
                    return;
                }
                desc.properties.push(PropertyTrack {
                    target: path.clone(),
                    component: "Transform".into(),
                    field: field.into(),
                    keys: keys
                        .into_iter()
                        .map(|(time, value)| PropertyKey {
                            time,
                            value: vector(&value),
                            ease: Default::default(),
                        })
                        .collect(),
                    window: None,
                });
            };
            track(
                "translation",
                recorded
                    .translation
                    .iter()
                    .map(|(t, v)| (*t, v.to_vec()))
                    .collect(),
            );
            track(
                "rotation",
                recorded
                    .rotation
                    .iter()
                    .map(|(t, v)| (*t, v.to_vec()))
                    .collect(),
            );
            track(
                "scale",
                recorded
                    .scale
                    .iter()
                    .map(|(t, v)| (*t, v.to_vec()))
                    .collect(),
            );
        }
        desc.camera = self
            .cuts
            .iter()
            .map(|(time, camera)| CameraCut {
                time: *time,
                camera: camera.clone(),
                blend: 0.0,
            })
            .collect();
        desc
    }

    /// The take written as a `*.sequence.ron`.
    pub fn to_ron(&self) -> String {
        let text = ron::ser::to_string_pretty(&self.sequence(), ron::ser::PrettyConfig::default())
            .unwrap_or_default();
        format!(
            "// A take recorded by the take recorder (Phase 81d): {} ticks, {:.3} s.\n{text}\n",
            self.ticks, self.time
        )
    }
}

/// An entity's path from the scene's top, if the path finds that entity again.
fn path_of(world: &World, entity: Entity) -> Option<String> {
    let mut names = Vec::new();
    let mut current = Some(entity);
    while let Some(e) = current {
        names.push(world.get::<Name>(e)?.0.clone());
        current = hierarchy::parent(world, e);
    }
    names.reverse();
    let path = names.join("/");
    (crate::sequences::find_path(world, &path) == Some(entity)).then_some(path)
}

/// Starts recording into a fresh [`TakeRecorder`]: these targets by path, or every named
/// top-level entity. What the world holds now is the take's first key, at 0.
pub fn start(world: &mut World, targets: Option<Vec<String>>) {
    let mut recorder = TakeRecorder::new(targets);
    sample(world, &mut recorder);
    world.insert_resource(recorder);
}

/// Stops recording, returning the take.
pub fn stop(world: &mut World) -> Option<TakeRecorder> {
    world.remove_resource::<TakeRecorder>()
}

/// Fixed update, last: keeps where every target is at the end of the tick.
pub fn record_take(world: &mut World) {
    let Some(mut recorder) = world.remove_resource::<TakeRecorder>() else {
        return;
    };
    let step = world
        .resource::<FixedTime>()
        .map_or(1.0 / 60.0, FixedTime::step_secs);
    // The sequence's own sum, step by step.
    recorder.time += step;
    recorder.ticks += 1;
    sample(world, &mut recorder);
    world.insert_resource(recorder);
}

/// Keeps the targets' transforms and the active camera at the recorder's time.
fn sample(world: &World, recorder: &mut TakeRecorder) {
    let time = recorder.time;
    let entities: Vec<(String, Entity)> = match &recorder.targets {
        Some(paths) => paths
            .iter()
            .filter_map(|p| crate::sequences::find_path(world, p).map(|e| (p.clone(), e)))
            .collect(),
        None => {
            let mut all: Vec<(String, Entity)> = world
                .query_ref::<(Entity, &Name, &Transform)>()
                .filter(|(e, ..)| hierarchy::parent(world, *e).is_none())
                .filter_map(|(e, ..)| path_of(world, e).map(|p| (p, e)))
                .collect();
            all.sort_by(|a, b| a.0.cmp(&b.0));
            all.dedup_by(|a, b| a.0 == b.0);
            all
        }
    };
    for (path, entity) in entities {
        let Some(transform) = world.get::<Transform>(entity) else {
            continue;
        };
        let recorded = recorder.recorded.entry(path).or_default();
        recorded
            .translation
            .push((time, transform.translation.to_array()));
        recorded
            .rotation
            .push((time, transform.rotation.to_array()));
        recorded.scale.push((time, transform.scale.to_array()));
    }
    let active = world
        .query_ref::<(Entity, &Camera)>()
        .find(|(_, c)| c.active)
        .and_then(|(e, _)| path_of(world, e));
    if active.is_some() && active != recorder.camera {
        recorder.cuts.push((time, active.clone().expect("checked")));
        recorder.camera = active;
    }
}
