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
//!
//! Phase 81a added what a cutscene is cut from: curve tracks (a number keyed with tangents,
//! as 80d's takes are), shots (each a cut to its camera), sub-sequences (played into the
//! sequence when it starts, [`SequenceDesc::flatten`]), fades over the frame ([`ScreenFade`],
//! drawn by [`draw_fade`]) and takes posing characters.
//!
//! ABI 1.51 (Phase 81) gave gameplay the rest of a player's controls, each kept on the fixed
//! tick: [`pause`] holds a sequence where it is; [`seek`] jumps it to a time, written on its next
//! tick without the moments in between; [`bind`] plays a path's tracks on another entity (a
//! cutscene played on whichever character the player has); [`play_shot`] plays one shot alone.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_anim::pose_keys::Take;
use ackee_core::math::{EulerRot, Quat};
use ackee_ecs::{Entity, World};
use ackee_reflect::PropertyValue;
use ackee_render::Camera;
use ackee_render::animation::Animator;
use ackee_scene::format::{CurveTrack, ParticleAction, SequenceDesc, SequenceStop};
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
    /// Takes read so far, by path; `None` for one that would not read.
    takes: HashMap<String, Option<Arc<Take>>>,
    /// The characters a take posed on the last tick, whose overrides go when it ends.
    posing: Vec<Entity>,
    /// Held where it is ([`pause`]): not moved on by the tick, a seek aside.
    pub paused: bool,
    /// Whether the moments at `time` itself are still to happen: on the first tick (keys at the
    /// start), and on the tick after a seek (keys at the time sought).
    fresh: bool,
    /// The time [`seek`] asked for, written on the next tick.
    seek: Option<f32>,
    /// Where it stops short of its end: a shot's end ([`play_shot`]), where moments are no
    /// longer reached (a shot is from its start until its end, as [`SequenceDesc::shot_at`]).
    until: Option<f32>,
    /// Paths played on other entities ([`bind`]), normalised, in the order bound.
    bindings: Vec<(String, Entity)>,
}

impl PlayingSequence {
    /// The entity a path of this sequence names: under an entity bound to it or a path above
    /// it, else [`find_path`]'s.
    pub fn find(&self, world: &World, path: &str) -> Option<Entity> {
        if !self.bindings.is_empty() {
            let path = normalise(path);
            for (bound, entity) in &self.bindings {
                if path == *bound {
                    return world.is_alive(*entity).then_some(*entity);
                }
                if let Some(rest) = path
                    .strip_prefix(bound.as_str())
                    .and_then(|rest| rest.strip_prefix('/'))
                {
                    return world
                        .is_alive(*entity)
                        .then(|| find_target(world, *entity, rest))
                        .flatten();
                }
            }
        }
        find_path(world, path)
    }

    /// Where the tick stops it: its shot's end, or its end.
    pub fn end(&self) -> f32 {
        self.until.unwrap_or_else(|| self.desc.duration())
    }

    /// Every path its tracks, cuts and takes name.
    fn paths(&self) -> impl Iterator<Item = &str> {
        let desc = &*self.desc;
        desc.properties
            .iter()
            .map(|t| t.target.as_str())
            .chain(desc.curves.iter().map(|t| t.target.as_str()))
            .chain(desc.camera.iter().map(|k| k.camera.as_str()))
            .chain(desc.animation.iter().map(|k| k.target.as_str()))
            .chain(desc.particles.iter().map(|k| k.target.as_str()))
            .chain(desc.events.iter().map(|k| k.target.as_str()))
            .chain(desc.takes.iter().map(|k| k.target.as_str()))
    }
}

/// A path with its empty parts left out (`"/Hero//Hand"` is `"Hero/Hand"`), as [`find_path`]
/// reads one.
fn normalise(path: &str) -> String {
    path.split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/")
}

/// How far a sequence has faded the frame and to what colour (Phase 81a), drawn over the
/// frame by [`draw_fade`]. Left as the last fade set it when its sequence ends with `Keep`
/// (a cutscene that fades out stays out), taken away with `Restore`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScreenFade {
    /// 0 clear, 1 all colour.
    pub amount: f32,
    /// Linear RGB.
    pub color: [f32; 3],
    /// The sequence that set it.
    pub sequence: u32,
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
    /// Pauses and seeks asked of the sequence being moved (by its own events), made once it is
    /// back in `playing`, in the order asked.
    asked: Vec<(u32, Asked)>,
}

/// A pause or seek asked of the sequence being moved.
#[derive(Debug, Clone, Copy)]
enum Asked {
    Pause(bool),
    Seek(f32),
}

impl Asked {
    fn apply(self, sequence: &mut PlayingSequence) {
        match self {
            Asked::Pause(paused) => sequence.paused = paused,
            Asked::Seek(time) => sequence.seek = Some(time.min(sequence.end())),
        }
    }
}

/// A sequence's path relative to the asset directory, or as given without one.
fn full_path(world: &World, path: &str) -> PathBuf {
    match world.resource::<crate::game::GameAssets>() {
        Some(assets) if Path::new(path).is_relative() => assets.root.join(path),
        _ => PathBuf::from(path),
    }
}

/// Starts the sequence in `path` (relative to the asset directory, or absolute), returning its
/// handle. Its first moments happen on the next fixed tick.
pub fn play(world: &mut World, path: &str) -> Result<u32, String> {
    let full = full_path(world, path);
    let desc = SequenceDesc::load(&full)?;
    Ok(play_desc(world, desc, &full))
}

/// Starts the shot `shot` of the sequence in `path` alone (ABI 1.51): from the shot's start, as
/// [`play`] starts a sequence from 0 (its first tick reaches the moments at the start), and
/// stopped at the shot's end, where its moments are no longer reached (the next shot's cut at
/// that time is not made); what it leaves is its `stop` setting's. A sub-sequence's shots are
/// the sequence's too; the first shot of the name is played. Err for a sequence that does not
/// load, a shot it has not got and one that is empty.
pub fn play_shot(world: &mut World, path: &str, shot: &str) -> Result<u32, String> {
    let full = full_path(world, path);
    let desc = flattened(world, SequenceDesc::load(&full)?, &full);
    let (start, end) = desc
        .shots
        .iter()
        .find(|s| s.name == shot)
        .map(|s| (s.start, s.end))
        .ok_or_else(|| format!("`{}` has no shot `{shot}`", full.display()))?;
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
        return Err(format!("the shot `{shot}` is empty"));
    }
    let handle = start_flat(world, desc, &full);
    let sequences = world.resource_mut::<Sequences>().expect("started above");
    let sequence = sequences.playing.last_mut().expect("started above");
    sequence.time = start;
    sequence.until = Some(end);
    Ok(handle)
}

/// Holds a playing sequence where it is (`paused`), or lets it go on (ABI 1.51). Held, its
/// moments and tracks stop moving; its fade, its takes' poses and its cameras stay as they are;
/// [`time`] keeps answering. Paused before its first tick, it does not start until let go.
/// Whether it is playing. Asked from its own event, it is made once the tick has moved it.
pub fn pause(world: &mut World, handle: u32, paused: bool) -> bool {
    ask(world, handle, Asked::Pause(paused))
}

/// Jumps a playing sequence to `seconds` (ABI 1.51): on its next tick, paused or not, its tracks
/// are written at that time and only the moments exactly at it happen (as the keys at 0 do on
/// a first tick) -- none of those between, so a cut, a sound or an event skipped over is not
/// made; from then on it moves on from there. A time past its end (a shot's end, for
/// [`play_shot`]) is its end, so it ends on that tick. False for a handle not playing and a
/// time that is not finite or below 0. [`time`] answers the time sought at once.
pub fn seek(world: &mut World, handle: u32, seconds: f32) -> bool {
    if !seconds.is_finite() || seconds < 0.0 {
        return false;
    }
    ask(world, handle, Asked::Seek(seconds))
}

/// A pause or seek of a playing sequence, at once, or once the tick has moved it when it is
/// the one moving.
fn ask(world: &mut World, handle: u32, asked: Asked) -> bool {
    let Some(sequences) = world.resource_mut::<Sequences>() else {
        return false;
    };
    if sequences.stopping.contains(&handle) {
        return false;
    }
    if sequences.moving.is_some_and(|(moving, _)| moving == handle) {
        sequences.asked.push((handle, asked));
        return true;
    }
    match sequences.playing.iter_mut().find(|s| s.handle == handle) {
        Some(sequence) => {
            asked.apply(sequence);
            true
        }
        None => false,
    }
}

/// Plays every track, cut, take and key of a sequence that names `path` -- or a path under it,
/// found under `entity` by the rest -- on `entity` instead (ABI 1.51): a cutscene played on
/// whichever character the player has. Bound again, the path moves to the new entity. False
/// once the sequence has had its first tick, for a handle not playing, a dead entity, and a
/// path none of its tracks names.
pub fn bind(world: &mut World, handle: u32, path: &str, entity: Entity) -> bool {
    let path = normalise(path);
    if path.is_empty() || !world.is_alive(entity) {
        return false;
    }
    let Some(sequences) = world.resource_mut::<Sequences>() else {
        return false;
    };
    let Some(sequence) = sequences
        .playing
        .iter_mut()
        .find(|s| s.handle == handle && !s.started)
    else {
        return false;
    };
    let named = sequence.paths().any(|named| {
        let named = normalise(named);
        named == path
            || named
                .strip_prefix(path.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    });
    if !named {
        return false;
    }
    match sequence
        .bindings
        .iter_mut()
        .find(|(bound, _)| *bound == path)
    {
        Some(binding) => binding.1 = entity,
        None => sequence.bindings.push((path, entity)),
    }
    true
}

/// How far a sequence has faded the frame ([`ScreenFade::amount`]), 0 without a fade.
pub fn fade(world: &World) -> f32 {
    world.resource::<ScreenFade>().map_or(0.0, |f| f.amount)
}

/// Starts a sequence already read. Its sub-sequences are read from the asset directory and
/// played into it ([`SequenceDesc::flatten`]); one that cannot be is left out, with an error.
pub fn play_desc(world: &mut World, desc: SequenceDesc, path: &Path) -> u32 {
    let desc = flattened(world, desc, path);
    start_flat(world, desc, path)
}

/// A sequence read, with its sub-sequences played into it and its shots made cuts.
fn flattened(world: &World, desc: SequenceDesc, path: &Path) -> SequenceDesc {
    match desc.subsequences.is_empty() && desc.shots.is_empty() {
        true => desc,
        false => {
            let root = asset_root(world, path);
            let mut load = |relative: &str| SequenceDesc::load(&root.join(relative));
            match desc.flatten(&mut load) {
                Ok(flat) => flat,
                Err(error) => {
                    ackee_core::log::error!(%error, sequence = %path.display(), "a sub-sequence is left out");
                    let mut flat = desc;
                    flat.subsequences.clear();
                    flat.flatten(&mut load).unwrap_or_default()
                }
            }
        }
    }
}

/// Starts a sequence already flattened, returning its handle.
fn start_flat(world: &mut World, mut desc: SequenceDesc, path: &Path) -> u32 {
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
        takes: HashMap::new(),
        posing: Vec::new(),
        paused: false,
        fresh: true,
        seek: None,
        until: None,
        bindings: Vec::new(),
    });
    handle
}

/// Where a sequence's files are found: the game's asset directory, or beside the sequence.
fn asset_root(world: &World, path: &Path) -> PathBuf {
    match world.resource::<crate::game::GameAssets>() {
        Some(assets) => assets.root.clone(),
        None => path.parent().map(Path::to_path_buf).unwrap_or_default(),
    }
}

/// The time a track that a sub-sequence placed is written at on a step from `from` to `now`:
/// `now` inside its window, the window's end on the step that leaves it, and not at all
/// before it or after. A track of the sequence's own is written every step.
pub fn window_time(window: Option<[f32; 2]>, from: f32, now: f32) -> Option<f32> {
    let Some([start, end]) = window else {
        return Some(now);
    };
    if now < start {
        None
    } else if now <= end {
        Some(now)
    } else if from < end {
        Some(end)
    } else {
        None
    }
}

/// A number written into one channel of a field's value: a number field whole, one number of
/// a vector or colour, or one angle (degrees, X then Y then Z) of a rotation. `None` when the
/// channel does not fit the field.
pub fn with_channel(value: PropertyValue, channel: Option<u8>, x: f32) -> Option<PropertyValue> {
    use PropertyValue as V;
    let c = channel.map(usize::from);
    Some(match (value, c) {
        (V::F32(_), None) => V::F32(x),
        (V::F64(_), None) => V::F64(f64::from(x)),
        (V::I32(_), None) => V::I32(x.round() as i32),
        (V::U32(_), None) => V::U32(x.round().max(0.0) as u32),
        (V::Vec2(mut v), Some(c)) if c < 2 => {
            v[c] = x;
            V::Vec2(v)
        }
        (V::Vec3(mut v), Some(c)) if c < 3 => {
            v[c] = x;
            V::Vec3(v)
        }
        (V::Vec4(mut v), Some(c)) if c < 4 => {
            v[c] = x;
            V::Vec4(v)
        }
        (V::Color(mut v), Some(c)) if c < 4 => {
            v[c] = x;
            V::Color(v)
        }
        (V::Quat(q), Some(c)) if c < 3 => {
            let (a, b, z) = Quat::from_array(q).normalize().to_euler(EulerRot::XYZ);
            let mut angles = [a, b, z];
            angles[c] = x.to_radians();
            V::Quat(Quat::from_euler(EulerRot::XYZ, angles[0], angles[1], angles[2]).to_array())
        }
        _ => return None,
    })
}

/// Writes a curve track's value at `time` into its field.
pub fn write_curve(
    world: &mut World,
    host: Option<&ScriptHost>,
    track: &CurveTrack,
    time: f32,
) -> Result<(), String> {
    let entity = find_path(world, &track.target);
    write_curve_on(world, host, entity, track, time)
}

/// [`write_curve`] into the entity the sequence found for the track.
fn write_curve_on(
    world: &mut World,
    host: Option<&ScriptHost>,
    entity: Option<Entity>,
    track: &CurveTrack,
    time: f32,
) -> Result<(), String> {
    let entity = entity.ok_or_else(|| format!("no entity `{}`", track.target))?;
    let now = read_field(world, host, entity, &track.component, &track.field)
        .ok_or_else(|| format!("no field `{}.{}`", track.component, track.field))?;
    let value = with_channel(now, track.channel, track.curve.evaluate(time)).ok_or_else(|| {
        format!(
            "channel {:?} does not fit `{}.{}`",
            track.channel, track.component, track.field
        )
    })?;
    write_field(world, host, entity, &track.component, &track.field, value)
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
/// event, it is the time this tick moves the sequence to; after a [`seek`], the time sought.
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
        .map(|s| s.seek.unwrap_or(s.time))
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
            let Some(entity) = sequence.find(world, &track.target) else {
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
/// that reached their end. A paused sequence is not moved, unless a seek is waiting: then its
/// tracks are written at the time sought and it stays paused there.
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
        if sequences.playing[index].paused && sequences.playing[index].seek.is_none() {
            continue;
        }
        let mut sequence = sequences.playing.remove(index);
        let to = match sequence.seek {
            Some(time) => time,
            None => (sequence.time + step).min(sequence.end()),
        };
        sequences.moving = Some((handle, to));
        let done = advance(world, host.as_mut(), &mut sequence, step);
        let sequences = world.resource_mut::<Sequences>().expect("checked above");
        sequences.moving = None;
        // Pauses and seeks its own events asked for, in order.
        let asked = std::mem::take(&mut sequences.asked);
        for (asked_of, asked) in asked {
            if asked_of == handle {
                asked.apply(&mut sequence);
            }
        }
        let done = done && sequence.seek.is_none();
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
    // A seek jumps to its time without moving on: the step is that instant alone.
    let jump = sequence.seek.take();
    let from = jump.unwrap_or(sequence.time);
    let to = match jump {
        Some(time) => time,
        None => from + step,
    };
    let fresh = sequence.fresh || jump.is_some();
    sequence.fresh = false;
    let until = sequence.until;
    // A key is reached by the step whose time span holds it; keys at the start by the first
    // step (and at the time sought by a seek's); a shot's moments stop short of its end.
    let reached = |time: f32| {
        (time > from || (fresh && time >= from))
            && time <= to
            && until.is_none_or(|until| time < until)
    };
    let said = |sequence: &mut PlayingSequence, what: String| {
        if sequence.warned.insert(what.clone()) {
            ackee_core::log::warn!(sequence = %sequence.path.display(), %what, "a sequence key is skipped");
        }
    };

    // Moments: cuts, clips, sounds, bursts and events, track by track.
    for cut in desc.camera.iter().filter(|k| reached(k.time)) {
        match sequence.find(world, &cut.camera) {
            Some(camera) if world.get::<Camera>(camera).is_some() => {
                cut_to(world, sequence, camera, cut.time, cut.blend)
            }
            _ => said(sequence, format!("no camera `{}`", cut.camera)),
        }
    }
    for key in desc.animation.iter().filter(|k| reached(k.time)) {
        let animator = sequence
            .find(world, &key.target)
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
        let emitter = sequence
            .find(world, &key.target)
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
            let entity = sequence
                .find(world, &key.target)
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
    let duration = sequence.end();
    let now = to.min(duration);
    for track in &desc.properties {
        let Some(at) = window_time(track.window, from, now) else {
            continue;
        };
        let result = (|| {
            let entity = sequence
                .find(world, &track.target)
                .ok_or_else(|| format!("no entity `{}`", track.target))?;
            let ty = field_type(
                world,
                host.as_deref(),
                entity,
                &track.component,
                &track.field,
            )
            .ok_or_else(|| format!("no field `{}.{}`", track.component, track.field))?;
            let value = evaluate(track, at, &ty).ok_or_else(|| {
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
    // Curve tracks after them, so a curve keying one number of a vector a property track also
    // keys has the last word on that number.
    for track in &desc.curves {
        let Some(at) = window_time(track.window, from, now) else {
            continue;
        };
        let entity = sequence.find(world, &track.target);
        if let Err(reason) = write_curve_on(world, host.as_deref(), entity, track, at) {
            said(sequence, reason);
        }
    }
    pose_takes(world, sequence, &desc, from, now);
    if !desc.fades.is_empty() {
        let (amount, color) = desc.fade_at(now);
        world.insert_resource(ScreenFade {
            amount,
            color,
            sequence: sequence.handle,
        });
    }

    blend_camera(world, sequence, now);
    sequence.time = now;
    to >= duration
}

/// Poses the characters the sequence's takes cover at `now`, and lets go of those a take
/// posed last tick and no longer does.
fn pose_takes(
    world: &mut World,
    sequence: &mut PlayingSequence,
    desc: &SequenceDesc,
    from: f32,
    now: f32,
) {
    let mut posing = Vec::new();
    for key in &desc.takes {
        if now < key.time {
            continue;
        }
        let take = match sequence.takes.get(&key.take) {
            Some(take) => take.clone(),
            None => {
                let root = asset_root(world, &sequence.path);
                let path = root.join(&key.take);
                let read = ackee_vfs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|text| Take::parse(&text, &path));
                let take = match read {
                    Ok(take) => Some(Arc::new(take)),
                    Err(error) => {
                        if sequence.warned.insert(format!("take {}", key.take)) {
                            ackee_core::log::warn!(sequence = %sequence.path.display(), %error, "a take did not read");
                        }
                        None
                    }
                };
                sequence.takes.insert(key.take.clone(), take.clone());
                take
            }
        };
        let Some(take) = take else {
            continue;
        };
        let length = match key.length > 0.0 {
            true => key.length,
            false => take.length,
        };
        let mut end = key.time + length.max(0.0);
        if let Some(until) = key.until {
            end = end.min(until);
        }
        let Some(at) = window_time(Some([key.time, end]), from, now) else {
            continue;
        };
        let Some(entity) = sequence.find(world, &key.target) else {
            if sequence
                .warned
                .insert(format!("no character `{}`", key.target))
            {
                ackee_core::log::warn!(sequence = %sequence.path.display(), target = %key.target, "a take's character is missing");
            }
            continue;
        };
        let Some(animator) = world.get_mut::<Animator>(entity) else {
            if sequence
                .warned
                .insert(format!("no animator `{}`", key.target))
            {
                ackee_core::log::warn!(sequence = %sequence.path.display(), target = %key.target, "a take's character has no animator");
            }
            continue;
        };
        let skeleton = animator.skeleton().clone();
        let base = take
            .base
            .as_ref()
            .and_then(|name| animator.clips().iter().find(|c| c.name == *name))
            .cloned();
        let pose = take.pose_at(&skeleton, base.as_ref(), None, at - key.time);
        for (joint, local) in pose.into_iter().enumerate() {
            animator.override_joint(joint, local, 1.0);
        }
        // Posed through the window's end on the step that leaves it, then let go.
        if now <= end {
            posing.push(entity);
        }
    }
    for entity in std::mem::take(&mut sequence.posing) {
        if !posing.contains(&entity)
            && let Some(animator) = world.get_mut::<Animator>(entity)
        {
            animator.clear_overrides();
        }
    }
    sequence.posing = posing;
}

/// Update: draws the fade a sequence left over the whole frame, under the captions.
pub fn draw_fade(world: &mut World) {
    let Some(fade) = world.resource::<ScreenFade>().copied() else {
        return;
    };
    if fade.amount <= 0.0 {
        return;
    }
    let Some(canvas) = world.resource_mut::<ackee_scene::ui::UiCanvas>() else {
        return;
    };
    let [width, height] = canvas.screen_size();
    let [r, g, b] = fade.color;
    canvas.rect([0.0, 0.0, width, height], [r, g, b, fade.amount.min(1.0)]);
}

/// Keeps what a `Restore` sequence will put back: every field its property tracks touch, and
/// which cameras are active.
fn remember(world: &World, host: Option<&ScriptHost>, sequence: &mut PlayingSequence) {
    if sequence.desc.stop != SequenceStop::Restore {
        return;
    }
    for track in &sequence.desc.properties {
        let Some(entity) = sequence.find(world, &track.target) else {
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
    for track in &sequence.desc.curves {
        let Some(entity) = sequence.find(world, &track.target) else {
            continue;
        };
        let already = sequence
            .saved
            .iter()
            .any(|(e, c, f, _)| *e == entity && *c == track.component && *f == track.field);
        if !already
            && let Some(value) = read_field(world, host, entity, &track.component, &track.field)
        {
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
    for &entity in &sequence.posing {
        if let Some(animator) = world.get_mut::<Animator>(entity) {
            animator.clear_overrides();
        }
    }
    if sequence.desc.stop == SequenceStop::Restore
        && world
            .resource::<ScreenFade>()
            .is_some_and(|f| f.sequence == sequence.handle)
    {
        world.remove_resource::<ScreenFade>();
    }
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
