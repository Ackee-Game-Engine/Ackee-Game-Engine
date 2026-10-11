//! Sequences (Phase 42b): `*.sequence.ron` files of tracks over the scene's entities --
//! properties and transforms, camera cuts and blends, clips on characters, sounds, emitters and
//! calls into gameplay code -- played on the fixed tick.
//!
//! A sequence is played by handle ([`play`], [`stop`], [`time`]) from gameplay code in any
//! language or from a graph's latent node. Each fixed tick moves every playing sequence on by
//! the fixed step: first the moments its step reached (cuts, clips, sounds, bursts, events),
//! once each, track by track and key by key; then its properties at the new time, as a property
//! clip writes them ([`crate::property_animation`]); then any camera blend. So a sequence does
//! the same thing on the same tick in C++, Rust and a graph, and in a replay.
//!
//! What a sequence leaves when it stops, at its end or part way, is its `stop` setting's:
//! `Keep` leaves everything as it last set it, `Restore` puts back every field and camera it
//! touched as they were before it started.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_render::Camera;
use ackee_scene::format::{ParticleAction, SequenceDesc, SequenceStop};
use ackee_scene::{Name, Transform, hierarchy};
use ackee_script_host::ScriptHost;

use crate::property_animation::{evaluate, field_type, find_target, read_field, write_field};

/// A field a sequence touched and what it held before.
type SavedField = (Entity, String, String, PropertyValue);

/// A camera blend under way: a camera of the sequence's own moving from where the frame was
/// drawn from to the camera cut to.
#[derive(Debug, Clone)]
struct Blend {
    camera: Entity,
    from: Transform,
    from_fov: f32,
    to: Entity,
    start: f32,
    seconds: f32,
}

/// One sequence playing.
#[derive(Debug, Clone)]
pub struct PlayingSequence {
    pub handle: u32,
    pub desc: Arc<SequenceDesc>,
    pub path: PathBuf,
    /// Seconds since it started.
    pub time: f32,
    started: bool,
    saved: Vec<SavedField>,
    cameras: Vec<(Entity, bool)>,
    blend: Option<Blend>,
    warned: HashSet<String>,
}

/// The sequences playing in a world, and the handles of those that ended on the last tick.
#[derive(Debug, Clone, Default)]
pub struct Sequences {
    next: u32,
    /// The sequences playing, in the order they started. While [`play_sequences`] moves one,
    /// that one is out of this list and in `moving`.
    pub playing: Vec<PlayingSequence>,
    /// Handles of the sequences that ran to their end on the last tick; each tick replaces
    /// them, so the list never grows.
    pub finished: Vec<u32>,
    /// The sequence [`play_sequences`] is moving now, by handle, with the time the tick is
    /// moving it to, so its own events can ask after it.
    moving: Option<(u32, f32)>,
    /// Whether [`play_sequences`] is under way: a stop asked for meanwhile, from a sequence's
    /// event, waits in `stopping` for the tick's end, when gameplay code is not running and
    /// fields can be put back through it.
    ticking: bool,
    /// Sequences asked to stop while [`play_sequences`] was under way.
    stopping: Vec<u32>,
}

/// Starts the sequence in `path` (relative to the asset directory, or absolute), returning its
/// handle. Its first moments happen on the next fixed tick.
pub fn play(world: &mut World, path: &str) -> Result<u32, String> {
    let full = match world.resource::<crate::game::GameAssets>() {
        Some(assets) if Path::new(path).is_relative() => assets.root.join(path),
        _ => PathBuf::from(path),
    };
    let desc = SequenceDesc::load(&full)?;
    Ok(play_desc(world, desc, &full))
}

/// Starts a sequence already read.
pub fn play_desc(world: &mut World, mut desc: SequenceDesc, path: &Path) -> u32 {
    for track in &mut desc.properties {
        track.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }
    if world.resource::<Sequences>().is_none() {
        world.insert_resource(Sequences::default());
    }
    let sequences = world.resource_mut::<Sequences>().expect("inserted above");
    sequences.next += 1;
    let handle = sequences.next;
    sequences.playing.push(PlayingSequence {
        handle,
        desc: Arc::new(desc),
        path: path.to_path_buf(),
        time: 0.0,
        started: false,
        saved: Vec::new(),
        cameras: Vec::new(),
        blend: None,
        warned: HashSet::new(),
    });
    handle
}

/// Stops a sequence, leaving what its `stop` setting says. Whether it was playing.
///
/// Asked from a sequence's event (while [`play_sequences`] runs), the stop takes effect at
/// once -- [`time`] answers `None` from then on, and a sequence stopping itself fires nothing
/// more -- and what it leaves is settled at the end of that tick, once gameplay code has
/// returned.
pub fn stop(world: &mut World, handle: u32) -> bool {
    let Some(sequences) = world.resource_mut::<Sequences>() else {
        return false;
    };
    let playing = sequences.playing.iter().any(|s| s.handle == handle)
        || sequences.moving.is_some_and(|(moving, _)| moving == handle);
    if !playing || sequences.stopping.contains(&handle) {
        return false;
    }
    if sequences.ticking {
        sequences.stopping.push(handle);
        return true;
    }
    let index = sequences
        .playing
        .iter()
        .position(|s| s.handle == handle)
        .expect("checked above");
    let sequence = sequences.playing.remove(index);
    finish(world, sequence);
    true
}

/// Seconds into a playing sequence; `None` once it has stopped. Asked from a sequence's own
/// event, it is the time this tick moves the sequence to.
pub fn time(world: &World, handle: u32) -> Option<f32> {
    let sequences = world.resource::<Sequences>()?;
    if sequences.stopping.contains(&handle) {
        return None;
    }
    if let Some((moving, time)) = sequences.moving
        && moving == handle
    {
        return Some(time);
    }
    sequences
        .playing
        .iter()
        .find(|s| s.handle == handle)
        .map(|s| s.time)
}

/// Whether the sequence `handle` has been asked to stop during this tick.
fn stopping(world: &World, handle: u32) -> bool {
    world
        .resource::<Sequences>()
        .is_some_and(|s| s.stopping.contains(&handle))
}

/// What the playing sequences hold now, for the game report: each one's time, and each number
/// its property tracks key, as `"<file> time"` and `"<file> <target> <component>.<field>"`,
/// the file relative to `root`. Vectors, rotations and the rest are left out: a sequence-driven
/// number (a light's intensity, a door's angle) is what makes a frame caught mid-sequence
/// comparable without a picture. Empty while none plays, so a run's report outside a sequence
/// is what it always was.
pub fn report(world: &World, root: &Path) -> BTreeMap<String, f64> {
    let mut out = BTreeMap::new();
    let Some(sequences) = world.resource::<Sequences>() else {
        return out;
    };
    let host = world.resource::<ScriptHost>();
    for sequence in &sequences.playing {
        let file = sequence
            .path
            .strip_prefix(root)
            .unwrap_or(&sequence.path)
            .to_string_lossy()
            .replace('\\', "/");
        out.insert(format!("{file} time"), f64::from(sequence.time));
        for track in &sequence.desc.properties {
            let Some(entity) = find_path(world, &track.target) else {
                continue;
            };
            let number = match read_field(world, host, entity, &track.component, &track.field) {
                Some(PropertyValue::F32(v)) => f64::from(v),
                Some(PropertyValue::F64(v)) => v,
                Some(PropertyValue::I32(v)) => f64::from(v),
                Some(PropertyValue::U32(v)) => f64::from(v),
                _ => continue,
            };
            out.insert(
                format!(
                    "{file} {} {}.{}",
                    track.target, track.component, track.field
                ),
                number,
            );
        }
    }
    out
}

/// The entity a sequence's path names: a top-level entity by name, then children by name.
pub fn find_path(world: &World, path: &str) -> Option<Entity> {
    let mut parts = path.split('/').filter(|p| !p.is_empty());
    let first = parts.next()?;
    let root = world
        .query_ref::<(Entity, &Name)>()
        .filter(|(e, _)| hierarchy::parent(world, *e).is_none())
        .find(|(_, n)| n.0 == first)
        .map(|(e, _)| e)?;
    let rest: Vec<&str> = parts.collect();
    find_target(world, root, &rest.join("/"))
}

/// A sequence to start on the first fixed tick, by path: what `ackee render --sequence` asks
/// the player for.
#[derive(Debug, Clone)]
pub struct StartSequence(pub String);

/// Fixed update: moves every playing sequence on by the fixed step.
///
/// The sequences move in the order they started, each taken out of the list only while it
/// moves, so an event can stop or ask after its own sequence or any other. Stops asked for
/// during the tick are settled at its end, in the order they were asked, then the sequences
/// that reached their end.
pub fn play_sequences(world: &mut World) {
    if let Some(StartSequence(path)) = world.remove_resource::<StartSequence>()
        && let Err(error) = play(world, &path)
    {
        ackee_core::log::error!(%error, "the sequence did not start");
    }
    let Some(sequences) = world.resource_mut::<Sequences>() else {
        return;
    };
    sequences.finished.clear();
    if sequences.playing.is_empty() {
        return;
    }
    // Sequences started by this tick's events are not moved until the next.
    let handles: Vec<u32> = sequences.playing.iter().map(|s| s.handle).collect();
    sequences.ticking = true;
    let step = world
        .resource::<ackee_core::FixedTime>()
        .map_or(0.0, ackee_core::FixedTime::step_secs);
    let mut host = world.remove_resource::<ScriptHost>();
    let mut ended = Vec::new();
    for handle in handles {
        let sequences = world.resource_mut::<Sequences>().expect("checked above");
        if sequences.stopping.contains(&handle) {
            continue;
        }
        let Some(index) = sequences.playing.iter().position(|s| s.handle == handle) else {
            continue;
        };
        let mut sequence = sequences.playing.remove(index);
        let to = (sequence.time + step).min(sequence.desc.duration());
        sequences.moving = Some((handle, to));
        let done = advance(world, host.as_mut(), &mut sequence, step);
        let sequences = world.resource_mut::<Sequences>().expect("checked above");
        sequences.moving = None;
        if done && !sequences.stopping.contains(&handle) {
            ended.push(sequence);
        } else {
            // Still playing, or stopped by an event and waiting for the tick's end in place.
            let index = index.min(sequences.playing.len());
            sequences.playing.insert(index, sequence);
        }
    }
    if let Some(host) = host {
        world.insert_resource(host);
    }
    let sequences = world.resource_mut::<Sequences>().expect("checked above");
    sequences.ticking = false;
    let stopping = std::mem::take(&mut sequences.stopping);
    for handle in stopping {
        stop(world, handle);
    }
    for sequence in ended {
        let handle = sequence.handle;
        finish(world, sequence);
        if let Some(sequences) = world.resource_mut::<Sequences>() {
            sequences.finished.push(handle);
        }
    }
}

/// One tick of one sequence; whether it has reached its end.
fn advance(
    world: &mut World,
    mut host: Option<&mut ScriptHost>,
    sequence: &mut PlayingSequence,
    step: f32,
) -> bool {
    let desc = sequence.desc.clone();
    if !sequence.started {
        sequence.started = true;
        remember(world, host.as_deref(), sequence);
    }
    let from = sequence.time;
    let to = from + step;
    // A key is reached by the step whose time span holds it; keys at 0 by the first step.
    let reached = |time: f32| (time > from || (from == 0.0 && time >= 0.0)) && time <= to;
    let said = |sequence: &mut PlayingSequence, what: String| {
        if sequence.warned.insert(what.clone()) {
            ackee_core::log::warn!(sequence = %sequence.path.display(), %what, "a sequence key is skipped");
        }
    };

    // Moments: cuts, clips, sounds, bursts and events, track by track.
    for cut in desc.camera.iter().filter(|k| reached(k.time)) {
        match find_path(world, &cut.camera) {
            Some(camera) if world.get::<Camera>(camera).is_some() => {
                cut_to(world, sequence, camera, cut.time, cut.blend)
            }
            _ => said(sequence, format!("no camera `{}`", cut.camera)),
        }
    }
    for key in desc.animation.iter().filter(|k| reached(k.time)) {
        let animator = find_path(world, &key.target)
            .and_then(|e| world.get_mut::<ackee_render::animation::Animator>(e));
        match animator {
            Some(animator) => {
                if !animator.play(&key.clip, key.blend, key.looping) {
                    said(
                        sequence,
                        format!("no clip `{}` on `{}`", key.clip, key.target),
                    );
                }
            }
            None => said(sequence, format!("no animator `{}`", key.target)),
        }
    }
    for key in desc.audio.iter().filter(|k| reached(k.time)) {
        if world.resource::<ackee_scene::EngineRequests>().is_none() {
            world.insert_resource(ackee_scene::EngineRequests::default());
        }
        let requests = world
            .resource_mut::<ackee_scene::EngineRequests>()
            .expect("inserted above");
        requests.sounds.push((key.sound.clone(), key.volume));
    }
    // Captions go where gameplay's `caption_show` sends them, and are shown, aged and drawn
    // with the sounds' own (Phase 59e).
    for key in desc.captions.iter().filter(|k| reached(k.time)) {
        if world
            .resource::<ackee_script_host::CaptionRequests>()
            .is_none()
        {
            world.insert_resource(ackee_script_host::CaptionRequests::default());
        }
        world
            .resource_mut::<ackee_script_host::CaptionRequests>()
            .expect("inserted above")
            .0
            .push((key.speaker.clone(), key.text.clone(), key.seconds));
    }
    for key in desc.particles.iter().filter(|k| reached(k.time)) {
        let emitter = find_path(world, &key.target)
            .and_then(|e| world.get_mut::<ackee_render::ParticleEmitter>(e));
        match emitter {
            Some(emitter) => match key.action {
                ParticleAction::Burst(count) => emitter.burst(count),
                ParticleAction::Start => emitter.emitting = true,
                ParticleAction::Stop => emitter.emitting = false,
            },
            None => said(sequence, format!("no emitter `{}`", key.target)),
        }
    }
    for key in desc.events.iter().filter(|k| reached(k.time)) {
        let Some(host) = host.as_deref_mut() else {
            said(sequence, "no gameplay code to call".to_owned());
            continue;
        };
        let result = (|| {
            let entity = find_path(world, &key.target)
                .ok_or_else(|| format!("no entity `{}`", key.target))?;
            let params = host
                .function_params(world, entity, &key.component, &key.function)
                .map_err(|e| e.to_string())?;
            if params.len() != key.args.len() {
                return Err(format!(
                    "`{}` takes {} arguments, the key gives {}",
                    key.function,
                    params.len(),
                    key.args.len()
                ));
            }
            let args = key
                .args
                .iter()
                .zip(&params)
                .map(|(literal, ty)| literal.to_value(ty))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| format!("an argument of `{}` does not fit it", key.function))?;
            host.call_function(world, entity, &key.component, &key.function, &args)
                .map(drop)
                .map_err(|e| e.to_string())
        })();
        if let Err(reason) = result {
            said(sequence, reason);
        }
        if stopping(world, sequence.handle) {
            // An event stopped its own sequence: nothing after it happens.
            return true;
        }
    }

    // Properties at the new time.
    let duration = desc.duration();
    let now = to.min(duration);
    for track in &desc.properties {
        let result = (|| {
            let entity = find_path(world, &track.target)
                .ok_or_else(|| format!("no entity `{}`", track.target))?;
            let ty = field_type(
                world,
                host.as_deref(),
                entity,
                &track.component,
                &track.field,
            )
            .ok_or_else(|| format!("no field `{}.{}`", track.component, track.field))?;
            let value = evaluate(track, now, &ty).ok_or_else(|| {
                format!(
                    "a key of `{}.{}` does not fit it",
                    track.component, track.field
                )
            })?;
            write_field(
                world,
                host.as_deref(),
                entity,
                &track.component,
                &track.field,
                value,
            )
        })();
        if let Err(reason) = result {
            said(sequence, reason);
        }
    }

    blend_camera(world, sequence, now);
    sequence.time = now;
    to >= duration
}

/// Keeps what a `Restore` sequence will put back: every field its property tracks touch, and
/// which cameras are active.
fn remember(world: &World, host: Option<&ScriptHost>, sequence: &mut PlayingSequence) {
    if sequence.desc.stop != SequenceStop::Restore {
        return;
    }
    for track in &sequence.desc.properties {
        let Some(entity) = find_path(world, &track.target) else {
            continue;
        };
        let already = sequence
            .saved
            .iter()
            .any(|(e, c, f, _)| *e == entity && *c == track.component && *f == track.field);
        if already {
            continue;
        }
        if let Some(value) = read_field(world, host, entity, &track.component, &track.field) {
            sequence
                .saved
                .push((entity, track.component.clone(), track.field.clone(), value));
        }
    }
    sequence.cameras = world
        .query_ref::<(Entity, &Camera)>()
        .map(|(e, c)| (e, c.active))
        .collect();
}

/// The camera the frame is drawn from now: the first active one, as the renderer picks it.
fn active_camera(world: &World) -> Option<Entity> {
    world
        .query_ref::<(Entity, &Camera)>()
        .find(|(_, c)| c.active)
        .map(|(e, _)| e)
}

fn set_active(world: &mut World, only: Entity) {
    let cameras: Vec<Entity> = world
        .query_ref::<(Entity, &Camera)>()
        .map(|(e, _)| e)
        .collect();
    for entity in cameras {
        if let Some(camera) = world.get_mut::<Camera>(entity) {
            camera.active = entity == only;
        }
    }
}

/// Cuts to `to`, or starts a blend to it over `seconds` from wherever the frame is drawn from.
fn cut_to(world: &mut World, sequence: &mut PlayingSequence, to: Entity, at: f32, seconds: f32) {
    if let Some(blend) = sequence.blend.take() {
        world.despawn(blend.camera);
    }
    let from = active_camera(world);
    let from_pose = from.and_then(|e| hierarchy::world_transform(world, e));
    if seconds <= 0.0 || from.is_none() || from == Some(to) || from_pose.is_none() {
        set_active(world, to);
        return;
    }
    let from_fov = from
        .and_then(|e| world.get::<Camera>(e))
        .map_or(1.0, |c| c.fov_y_radians);
    let mut camera = world
        .get::<Camera>(to)
        .cloned()
        .expect("checked by the caller");
    camera.active = true;
    camera.fov_y_radians = from_fov;
    let pose = from_pose.expect("checked above");
    let blend_camera = world.spawn_bundle((pose, camera, Name("Sequence camera".into())));
    set_active(world, blend_camera);
    sequence.blend = Some(Blend {
        camera: blend_camera,
        from: pose,
        from_fov,
        to,
        start: at,
        seconds,
    });
}

/// Moves a blend's camera on to `time`, handing over to the camera cut to at its end.
fn blend_camera(world: &mut World, sequence: &mut PlayingSequence, time: f32) {
    let Some(blend) = sequence.blend.clone() else {
        return;
    };
    let f = ((time - blend.start) / blend.seconds).clamp(0.0, 1.0);
    if f >= 1.0 {
        world.despawn(blend.camera);
        set_active(world, blend.to);
        sequence.blend = None;
        return;
    }
    let eased = f * f * (3.0 - 2.0 * f);
    let target = hierarchy::world_transform(world, blend.to).unwrap_or(blend.from);
    let to_fov = world
        .get::<Camera>(blend.to)
        .map_or(blend.from_fov, |c| c.fov_y_radians);
    if let Some(transform) = world.get_mut::<Transform>(blend.camera) {
        *transform = blend.from.lerp(&target, eased);
    }
    if let Some(camera) = world.get_mut::<Camera>(blend.camera) {
        camera.fov_y_radians = blend.from_fov + (to_fov - blend.from_fov) * eased;
    }
}

/// A sequence stopped: its blend camera goes, and a `Restore` sequence puts back what it
/// touched.
fn finish(world: &mut World, sequence: PlayingSequence) {
    if let Some(blend) = &sequence.blend {
        world.despawn(blend.camera);
        if sequence.desc.stop == SequenceStop::Keep {
            set_active(world, blend.to);
        }
    }
    if sequence.desc.stop != SequenceStop::Restore {
        return;
    }
    let host = world.remove_resource::<ScriptHost>();
    for (entity, component, field, value) in sequence.saved {
        let _ = write_field(world, host.as_ref(), entity, &component, &field, value);
    }
    if let Some(host) = host {
        world.insert_resource(host);
    }
    for (entity, active) in sequence.cameras {
        if let Some(camera) = world.get_mut::<Camera>(entity) {
            camera.active = active;
        }
    }
}
