//! The sequencer (Phase 42c): `*.sequence.ron` files edited a change at a time as undo steps,
//! keys added, moved, eased and removed, and a sequence scrubbed in the scene view.
//!
//! **Edits are the file's.** Each change reads the file, changes it and writes it back as one
//! step of the scene's history, so undo and redo work on sequences as they do on materials and
//! particles, and the panel shows what the file holds.
//!
//! **Scrubbing is the world's.** Scrubbing writes what the sequence keys at a time into the
//! editor's world -- the entities' components, through the same reflection a playing sequence
//! uses -- and keeps what was there first; ending the scrub puts it back. The scene's
//! descriptions are never touched, so a scrub never changes what is saved, and no history step
//! is made. Moments (sounds, events, bursts) do not happen while scrubbing.
//!
//! **Cinematics (Phase 81a, 81e).** Curve tracks keyed with Phase 80d's curves and tangents,
//! shots, sub-sequences, fades, takes and captions are edited here too, each a moment or a
//! stretch on the timeline that is added, moved and taken away as an undo step of the file
//! ([`Moment`]). Scrubbing shows the sequence as it plays: sub-sequences played into it and
//! curve tracks written with the property tracks.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::{Entity, World};
use ackee_engine::property_animation::{evaluate, field_type, read_field, write_field};
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::format::{
    CaptionKey, CurveTrack, Ease, FadeKey, PropertyKey, PropertyLiteral, PropertyTrack,
    SequenceDesc, ShotDesc, SubSequenceKey, TakeKey,
};
use ackee_engine::script_host::ScriptHost;
use ackee_engine::sequences::{find_path, with_channel, write_curve};

use crate::editor::Editor;
use crate::history::Edit;

/// A field a scrub changed and what it held before.
type Saved = (Entity, String, String, PropertyValue);

/// What a scrub has changed in the world, to put back.
#[derive(Debug, Default)]
pub struct SequenceScrub {
    saved: Vec<Saved>,
    /// The time last shown.
    pub time: Option<f32>,
}

impl SequenceScrub {
    pub fn is_active(&self) -> bool {
        self.time.is_some()
    }
}

/// Adds a key at `time`, or replaces the one already there, keeping the keys in time order;
/// returns its index.
pub fn set_key(track: &mut PropertyTrack, time: f32, value: PropertyLiteral) -> usize {
    let time = time.max(0.0);
    if let Some(i) = track.keys.iter().position(|k| (k.time - time).abs() < 1e-4) {
        track.keys[i].value = value;
        return i;
    }
    let i = track.keys.partition_point(|k| k.time <= time);
    track.keys.insert(
        i,
        PropertyKey {
            time,
            value,
            ease: Ease::Linear,
        },
    );
    i
}

/// Moves key `index` to `time`, keeping the keys in time order; returns where it went.
pub fn move_key(track: &mut PropertyTrack, index: usize, time: f32) -> usize {
    if index >= track.keys.len() {
        return index;
    }
    let mut key = track.keys.remove(index);
    key.time = time.max(0.0);
    let i = track.keys.partition_point(|k| k.time <= key.time);
    track.keys.insert(i, key);
    i
}

/// A reflected value as a key writes it.
pub fn literal(value: &PropertyValue) -> Option<PropertyLiteral> {
    use PropertyValue as V;
    let numbers = |v: &[f32]| PropertyLiteral::Vector(v.iter().map(|x| f64::from(*x)).collect());
    Some(match value {
        V::Bool(b) => PropertyLiteral::Bool(*b),
        V::I32(n) => PropertyLiteral::Number(f64::from(*n)),
        V::I64(n) => PropertyLiteral::Number(*n as f64),
        V::U32(n) => PropertyLiteral::Number(f64::from(*n)),
        V::U64(n) => PropertyLiteral::Number(*n as f64),
        V::F32(x) => PropertyLiteral::Number(f64::from(*x)),
        V::F64(x) => PropertyLiteral::Number(*x),
        V::Vec2(v) => numbers(v),
        V::Vec3(v) => numbers(v),
        V::Vec4(v) | V::Quat(v) | V::Color(v) => numbers(v),
        V::String(s) | V::Asset(s) => PropertyLiteral::Text(s.clone()),
        V::Enum(n) => PropertyLiteral::Number(f64::from(*n)),
        _ => return None,
    })
}

/// Something on the timeline that is not a property key (Phase 81a, 81e): a camera cut, a
/// shot, a sub-sequence, a fade, a take or a caption, by its index in its list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Moment {
    Cut(usize),
    Shot(usize),
    SubSequence(usize),
    Fade(usize),
    Take(usize),
    Caption(usize),
}

/// When a moment starts, and how long it lasts (0 for an instant), or `None` for one that is
/// not there.
pub fn moment_span(desc: &SequenceDesc, moment: Moment) -> Option<(f32, f32)> {
    Some(match moment {
        Moment::Cut(i) => (desc.camera.get(i)?.time, desc.camera.get(i)?.blend),
        Moment::Shot(i) => {
            let shot = desc.shots.get(i)?;
            (shot.start, (shot.end - shot.start).max(0.0))
        }
        Moment::SubSequence(i) => {
            let key = desc.subsequences.get(i)?;
            (key.time, key.length)
        }
        Moment::Fade(i) => (desc.fades.get(i)?.time, desc.fades.get(i)?.seconds),
        Moment::Take(i) => (desc.takes.get(i)?.time, desc.takes.get(i)?.length),
        Moment::Caption(i) => (desc.captions.get(i)?.time, desc.captions.get(i)?.seconds),
    })
}

/// Moves a list's entry `index` to where `time` puts it among the others, keeping the list in
/// time order; returns where it went.
fn reorder<T>(list: &mut Vec<T>, index: usize, time: impl Fn(&T) -> f32) -> usize {
    let item = list.remove(index);
    let at = time(&item);
    let to = list.partition_point(|other| time(other) <= at);
    list.insert(to, item);
    to
}

/// Moves a moment to start at `time` (a shot keeps its length), keeping its list in time
/// order; returns it as it is now named.
pub fn move_moment(desc: &mut SequenceDesc, moment: Moment, time: f32) -> Option<Moment> {
    let time = time.max(0.0);
    moment_span(desc, moment)?;
    Some(match moment {
        Moment::Cut(i) => {
            desc.camera[i].time = time;
            Moment::Cut(reorder(&mut desc.camera, i, |k| k.time))
        }
        Moment::Shot(i) => {
            let shot = &mut desc.shots[i];
            let length = shot.end - shot.start;
            shot.start = time;
            shot.end = time + length;
            Moment::Shot(reorder(&mut desc.shots, i, |k| k.start))
        }
        Moment::SubSequence(i) => {
            desc.subsequences[i].time = time;
            Moment::SubSequence(reorder(&mut desc.subsequences, i, |k| k.time))
        }
        Moment::Fade(i) => {
            desc.fades[i].time = time;
            Moment::Fade(reorder(&mut desc.fades, i, |k| k.time))
        }
        Moment::Take(i) => {
            desc.takes[i].time = time;
            Moment::Take(reorder(&mut desc.takes, i, |k| k.time))
        }
        Moment::Caption(i) => {
            desc.captions[i].time = time;
            Moment::Caption(reorder(&mut desc.captions, i, |k| k.time))
        }
    })
}

/// Takes a moment away. Whether it was there.
pub fn remove_moment(desc: &mut SequenceDesc, moment: Moment) -> bool {
    if moment_span(desc, moment).is_none() {
        return false;
    }
    match moment {
        Moment::Cut(i) => drop(desc.camera.remove(i)),
        Moment::Shot(i) => drop(desc.shots.remove(i)),
        Moment::SubSequence(i) => drop(desc.subsequences.remove(i)),
        Moment::Fade(i) => drop(desc.fades.remove(i)),
        Moment::Take(i) => drop(desc.takes.remove(i)),
        Moment::Caption(i) => drop(desc.captions.remove(i)),
    }
    true
}

/// Adds a shot in start order; returns it.
pub fn add_shot(desc: &mut SequenceDesc, shot: ShotDesc) -> Moment {
    let at = desc.shots.partition_point(|s| s.start <= shot.start);
    desc.shots.insert(at, shot);
    Moment::Shot(at)
}

/// Adds a caption in time order (Phase 81e); returns it.
pub fn add_caption(desc: &mut SequenceDesc, caption: CaptionKey) -> Moment {
    let at = desc.captions.partition_point(|c| c.time <= caption.time);
    desc.captions.insert(at, caption);
    Moment::Caption(at)
}

/// Adds a fade in time order; returns it.
pub fn add_fade(desc: &mut SequenceDesc, fade: FadeKey) -> Moment {
    let at = desc.fades.partition_point(|f| f.time <= fade.time);
    desc.fades.insert(at, fade);
    Moment::Fade(at)
}

/// Adds a sub-sequence in time order; returns it.
pub fn add_subsequence(desc: &mut SequenceDesc, key: SubSequenceKey) -> Moment {
    let at = desc.subsequences.partition_point(|k| k.time <= key.time);
    desc.subsequences.insert(at, key);
    Moment::SubSequence(at)
}

/// Adds a take in time order; returns it.
pub fn add_take(desc: &mut SequenceDesc, key: TakeKey) -> Moment {
    let at = desc.takes.partition_point(|k| k.time <= key.time);
    desc.takes.insert(at, key);
    Moment::Take(at)
}

/// The number a curve track keys, as the world holds it now: the field, or its channel (a
/// rotation's in degrees).
pub fn curve_value(value: &PropertyValue, channel: Option<u8>) -> Option<f32> {
    use PropertyValue as V;
    let c = channel.map(usize::from);
    Some(match (value, c) {
        (V::F32(x), None) => *x,
        (V::F64(x), None) => *x as f32,
        (V::I32(x), None) => *x as f32,
        (V::U32(x), None) => *x as f32,
        (V::Vec2(v), Some(c)) => *v.get(c)?,
        (V::Vec3(v), Some(c)) => *v.get(c)?,
        (V::Vec4(v) | V::Color(v), Some(c)) => *v.get(c)?,
        (V::Quat(q), Some(c)) if c < 3 => {
            let (a, b, z) = ackee_engine::core::math::Quat::from_array(*q)
                .normalize()
                .to_euler(ackee_engine::core::math::EulerRot::XYZ);
            [a, b, z][c].to_degrees()
        }
        _ => return None,
    })
}

/// The camera a sequence draws from at `time`, by path: the last cut reached, or `None`
/// before the first.
pub fn camera_at(desc: &SequenceDesc, time: f32) -> Option<&str> {
    desc.camera
        .iter()
        .filter(|cut| cut.time <= time)
        .max_by(|a, b| a.time.total_cmp(&b.time))
        .map(|cut| cut.camera.as_str())
}

impl Editor {
    /// Reads a sequence file.
    pub fn load_sequence_file(&self, path: &Path) -> Result<SequenceDesc, String> {
        SequenceDesc::load(path)
    }

    /// Writes a sequence file as an undo step labelled `label`.
    pub fn save_sequence_file(
        &mut self,
        path: &Path,
        desc: &SequenceDesc,
        label: &str,
    ) -> Result<(), String> {
        self.save_sequence_file_merging(path, desc, label, None)
    }

    /// The same, merged into the last step when that had the same `merge_key`: a drag's
    /// changes, one step.
    pub fn save_sequence_file_merging(
        &mut self,
        path: &Path,
        desc: &SequenceDesc,
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let relative = path
            .strip_prefix(self.asset_root())
            .map_err(|_| "the sequence is outside the asset directory".to_owned())?
            .to_path_buf();
        let before = std::fs::read_to_string(path).ok();
        let after = ron::ser::to_string_pretty(desc, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())?;
        self.perform(
            Edit::File {
                path: relative,
                before,
                after: Some(after),
            },
            label,
            merge_key,
        )?;
        Ok(())
    }

    /// Makes a new, empty sequence in `dir`, "New Sequence.sequence.ron" or the first free name
    /// like it, as an undo step, and returns it.
    pub fn new_sequence_file(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let path = (1..)
            .map(|n| match n {
                1 => dir.join("New Sequence.sequence.ron"),
                n => dir.join(format!("New Sequence ({n}).sequence.ron")),
            })
            .find(|p| !p.exists())
            .expect("some name is free");
        self.save_sequence_file(&path, &SequenceDesc::default(), "New Sequence")?;
        Ok(path)
    }

    /// Changes a sequence file as one undo step: read, changed, written. Returns what it holds
    /// now.
    pub fn edit_sequence(
        &mut self,
        path: &Path,
        label: &str,
        change: impl FnOnce(&mut SequenceDesc) -> Result<(), String>,
    ) -> Result<SequenceDesc, String> {
        self.edit_sequence_merging(path, label, None, change)
    }

    /// The same, merged into the last step when that had the same `merge_key`.
    pub fn edit_sequence_merging(
        &mut self,
        path: &Path,
        label: &str,
        merge_key: Option<String>,
        change: impl FnOnce(&mut SequenceDesc) -> Result<(), String>,
    ) -> Result<SequenceDesc, String> {
        let mut desc = self.load_sequence_file(path)?;
        change(&mut desc)?;
        self.save_sequence_file_merging(path, &desc, label, merge_key)?;
        Ok(desc)
    }

    /// The path a sequence names an entity by: its name and its ancestors', from the top.
    pub fn sequence_path(&self, entity: Entity) -> Option<String> {
        let world = &self.world;
        let mut names = Vec::new();
        let mut current = Some(entity);
        while let Some(e) = current {
            names.push(world.get::<ackee_engine::scene::Name>(e)?.0.clone());
            current = ackee_engine::scene::hierarchy::parent(world, e);
        }
        names.reverse();
        Some(names.join("/"))
    }

    /// Keys property track `track` of the sequence at `time` with the value its field holds
    /// in the world now -- the "record what I set" button -- as one undo step.
    pub fn key_from_world(
        &mut self,
        path: &Path,
        track: usize,
        time: f32,
    ) -> Result<SequenceDesc, String> {
        let desc = self.load_sequence_file(path)?;
        let t = desc.properties.get(track).ok_or("no such track")?.clone();
        let value = {
            let world = &self.world;
            let entity =
                find_path(world, &t.target).ok_or_else(|| format!("no entity `{}`", t.target))?;
            let host = world.resource::<ScriptHost>();
            read_field(world, host, entity, &t.component, &t.field)
                .ok_or_else(|| format!("no field `{}.{}`", t.component, t.field))?
        };
        let literal = literal(&value).ok_or("that field cannot be keyed")?;
        self.edit_sequence(path, "Key", |desc| {
            set_key(&mut desc.properties[track], time, literal);
            Ok(())
        })
    }

    /// Keys curve track `track` of the sequence at `time` with the number its field (or
    /// channel) holds in the world now, as one undo step (Phase 81a).
    pub fn key_curve_from_world(
        &mut self,
        path: &Path,
        track: usize,
        time: f32,
    ) -> Result<SequenceDesc, String> {
        let desc = self.load_sequence_file(path)?;
        let t = desc.curves.get(track).ok_or("no such curve track")?.clone();
        let value = {
            let world = &self.world;
            let entity =
                find_path(world, &t.target).ok_or_else(|| format!("no entity `{}`", t.target))?;
            let host = world.resource::<ScriptHost>();
            let now = read_field(world, host, entity, &t.component, &t.field)
                .ok_or_else(|| format!("no field `{}.{}`", t.component, t.field))?;
            curve_value(&now, t.channel).ok_or("that channel cannot be keyed")?
        };
        self.edit_sequence(path, "Key Curve", |desc| {
            desc.curves[track].curve.set_key(time.max(0.0), value);
            Ok(())
        })
    }

    /// Adds a curve track for `component.field` (or one channel of it) of the entity at
    /// `target`, as one undo step. A track whose channel does not fit the field is refused.
    pub fn add_curve_track(
        &mut self,
        path: &Path,
        target: &str,
        component: &str,
        field: &str,
        channel: Option<u8>,
    ) -> Result<SequenceDesc, String> {
        {
            let world = &self.world;
            let entity = find_path(world, target).ok_or_else(|| format!("no entity `{target}`"))?;
            let now = read_field(
                world,
                world.resource::<ScriptHost>(),
                entity,
                component,
                field,
            )
            .ok_or_else(|| format!("no field `{component}.{field}`"))?;
            with_channel(now, channel, 0.0)
                .ok_or_else(|| format!("channel {channel:?} does not fit `{component}.{field}`"))?;
        }
        let track = CurveTrack {
            target: target.to_owned(),
            component: component.to_owned(),
            field: field.to_owned(),
            channel,
            ..Default::default()
        };
        self.edit_sequence(path, "Add Curve Track", |desc| {
            desc.curves.push(track);
            Ok(())
        })
    }

    /// Shows the sequence at `time` in the world, keeping what it changes for
    /// [`Editor::end_scrub`]. Nothing is saved and no step is made. Sub-sequences are played
    /// into it and shots made cuts first, as a playing sequence is ([`SequenceDesc::flatten`]);
    /// one that cannot be is shown without its sub-sequences.
    pub fn scrub_sequence(&mut self, scrub: &mut SequenceScrub, desc: &SequenceDesc, time: f32) {
        let root = self.asset_root().to_path_buf();
        let mut load = |p: &str| SequenceDesc::load(&root.join(p));
        let flat = desc.flatten(&mut load).unwrap_or_else(|_| {
            let mut own = desc.clone();
            own.subsequences.clear();
            own
        });
        let desc = &flat;
        let host = self.world.remove_resource::<ScriptHost>();
        let world: &mut World = &mut self.world;
        for track in &desc.curves {
            let Some(entity) = find_path(world, &track.target) else {
                continue;
            };
            let kept = scrub
                .saved
                .iter()
                .any(|(e, c, f, _)| *e == entity && *c == track.component && *f == track.field);
            if !kept
                && let Some(before) =
                    read_field(world, host.as_ref(), entity, &track.component, &track.field)
            {
                scrub
                    .saved
                    .push((entity, track.component.clone(), track.field.clone(), before));
            }
        }
        for track in &desc.properties {
            let Some(entity) = find_path(world, &track.target) else {
                continue;
            };
            let Some(ty) = field_type(world, host.as_ref(), entity, &track.component, &track.field)
            else {
                continue;
            };
            let kept = scrub
                .saved
                .iter()
                .any(|(e, c, f, _)| *e == entity && *c == track.component && *f == track.field);
            if !kept
                && let Some(before) =
                    read_field(world, host.as_ref(), entity, &track.component, &track.field)
            {
                scrub
                    .saved
                    .push((entity, track.component.clone(), track.field.clone(), before));
            }
            let at = match track.window {
                Some([start, _]) if time < start => continue,
                Some([_, end]) => time.min(end),
                None => time,
            };
            if let Some(value) = evaluate(track, at, &ty) {
                let _ = write_field(
                    world,
                    host.as_ref(),
                    entity,
                    &track.component,
                    &track.field,
                    value,
                );
            }
        }
        for track in &desc.curves {
            let at = match track.window {
                Some([start, _]) if time < start => continue,
                Some([_, end]) => time.min(end),
                None => time,
            };
            let _ = write_curve(world, host.as_ref(), track, at);
        }
        if let Some(host) = host {
            self.world.insert_resource(host);
        }
        scrub.time = Some(time);
    }

    /// Puts back everything a scrub changed.
    pub fn end_scrub(&mut self, scrub: &mut SequenceScrub) {
        let host = self.world.remove_resource::<ScriptHost>();
        for (entity, component, field, value) in scrub.saved.drain(..).rev() {
            let _ = write_field(
                &mut self.world,
                host.as_ref(),
                entity,
                &component,
                &field,
                value,
            );
        }
        if let Some(host) = host {
            self.world.insert_resource(host);
        }
        scrub.time = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_stay_in_time_order() {
        let mut track = PropertyTrack::default();
        assert_eq!(set_key(&mut track, 1.0, PropertyLiteral::Number(1.0)), 0);
        assert_eq!(set_key(&mut track, 0.5, PropertyLiteral::Number(0.5)), 0);
        assert_eq!(set_key(&mut track, 2.0, PropertyLiteral::Number(2.0)), 2);
        // The same time again replaces the key.
        assert_eq!(set_key(&mut track, 1.0, PropertyLiteral::Number(9.0)), 1);
        assert_eq!(track.keys.len(), 3);
        assert_eq!(track.keys[1].value, PropertyLiteral::Number(9.0));
        // Dragged past its neighbours, it goes where its time puts it.
        assert_eq!(move_key(&mut track, 0, 3.0), 2);
        let times: Vec<f32> = track.keys.iter().map(|k| k.time).collect();
        assert_eq!(times, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn moments_move_in_time_order_and_shots_keep_their_length() {
        let mut desc: SequenceDesc = ron::from_str(
            r#"(
                shots: [(name: "A", start: 0.0, end: 1.0, camera: "Wide"),
                        (name: "B", start: 1.0, end: 3.0, camera: "Close")],
                captions: [(time: 0.5, text: "one", seconds: 1.0),
                           (time: 2.0, text: "two", seconds: 1.0)],
            )"#,
        )
        .unwrap();
        // The second shot dragged before the first goes first and is still two seconds long.
        let moved = move_moment(&mut desc, Moment::Shot(1), 0.0).unwrap();
        assert_eq!(moved, Moment::Shot(1), "a tie stays after");
        let moved = move_moment(&mut desc, Moment::Shot(0), 4.0).unwrap();
        assert_eq!(moved, Moment::Shot(1));
        assert_eq!(desc.shots[1].name, "A");
        assert_eq!((desc.shots[1].start, desc.shots[1].end), (4.0, 5.0));
        // A caption dragged past the other.
        assert_eq!(
            move_moment(&mut desc, Moment::Caption(0), 3.0),
            Some(Moment::Caption(1))
        );
        assert_eq!(desc.captions[1].text, "one");
        assert_eq!(moment_span(&desc, Moment::Caption(1)), Some((3.0, 1.0)));
        assert!(remove_moment(&mut desc, Moment::Caption(0)));
        assert!(!remove_moment(&mut desc, Moment::Caption(5)));
        assert_eq!(desc.captions.len(), 1);
    }

    #[test]
    fn a_curve_reads_its_channel_from_a_value() {
        assert_eq!(curve_value(&PropertyValue::F32(2.5), None), Some(2.5));
        assert_eq!(
            curve_value(&PropertyValue::Vec3([1.0, 2.0, 3.0]), Some(1)),
            Some(2.0)
        );
        assert_eq!(
            curve_value(&PropertyValue::Vec3([1.0, 2.0, 3.0]), None),
            None
        );
        let quarter = ackee_engine::core::math::Quat::from_rotation_y(90f32.to_radians());
        let yaw = curve_value(&PropertyValue::Quat(quarter.to_array()), Some(1)).unwrap();
        assert!((yaw - 90.0).abs() < 1e-3, "{yaw}");
    }

    #[test]
    fn the_camera_is_the_last_cut_reached() {
        let desc: SequenceDesc = ron::from_str(
            r#"(camera: [(time: 1.0, camera: "B"), (time: 0.0, camera: "A"), (time: 3.0, camera: "C")])"#,
        )
        .unwrap();
        assert_eq!(camera_at(&desc, 0.5), Some("A"));
        assert_eq!(camera_at(&desc, 2.0), Some("B"));
        assert_eq!(camera_at(&desc, 9.0), Some("C"));
    }
}
