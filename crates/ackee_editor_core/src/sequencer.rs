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

use std::path::{Path, PathBuf};

use ackee_engine::ecs::{Entity, World};
use ackee_engine::property_animation::{evaluate, field_type, read_field, write_field};
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::format::{
    Ease, PropertyKey, PropertyLiteral, PropertyTrack, SequenceDesc,
};
use ackee_engine::script_host::ScriptHost;
use ackee_engine::sequences::find_path;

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

    /// Shows the sequence at `time` in the world, keeping what it changes for
    /// [`Editor::end_scrub`]. Nothing is saved and no step is made.
    pub fn scrub_sequence(&mut self, scrub: &mut SequenceScrub, desc: &SequenceDesc, time: f32) {
        let host = self.world.remove_resource::<ScriptHost>();
        let world: &mut World = &mut self.world;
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
            if let Some(value) = evaluate(track, time, &ty) {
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
