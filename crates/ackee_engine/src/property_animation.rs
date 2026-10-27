//! Property animation (Phase 42a): clips that key any reflected field over time, played on the
//! fixed tick.
//!
//! A [`PropertyClip`] is tracks of keys, each track a field of a component of the clip's
//! entity or a child of it named by path. Engine components are found as gameplay code finds
//! them (ADR 0013's [`EngineComponents`]) and gameplay components through the script host's
//! reflection (ADR 0012), so a clip can turn a door's `Transform`, fade a `PointLight` and
//! count down a module's `fuse` field alike. Values are blended by kind -- numbers and vectors
//! in a line, quaternions on the sphere, the rest stepped -- and eased per key.
//!
//! This generalises what `probe_keyframes.rs` does for one kind of value (a probe volume keyed
//! by the hour): here the value is any field and the clock is the clip's own, moved by the
//! fixed step, so a clip reads the same value on the same tick in every language and replay.
//! A track whose component or field is not there is skipped with a warning, once, as a graph's
//! unknown keys are: a clip outlives the fields it was written against.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ackee_ecs::{Component, Entity, World};
use ackee_reflect::{PropertyValue, TypeDesc};
use ackee_scene::format::{Ease, PropertyClip, PropertyTrack};
use ackee_scene::reflected::EngineComponents;
use ackee_scene::{Name, hierarchy};
use ackee_script_host::ScriptHost;

/// An entity playing a property clip.
#[derive(Debug, Clone)]
pub struct PropertyAnimator {
    pub clip: Arc<PropertyClip>,
    /// The file it was read from, for messages and hot reload.
    pub path: PathBuf,
    /// Seconds into the clip.
    pub time: f32,
    pub playing: bool,
    pub speed: f32,
    /// Tracks already warned about, by index, so a missing field is said once.
    warned: Vec<bool>,
}

impl Component for PropertyAnimator {}

impl PropertyAnimator {
    pub fn new(clip: PropertyClip, path: &Path) -> Self {
        let warned = vec![false; clip.tracks.len()];
        Self {
            clip: Arc::new(sorted(clip)),
            path: path.to_path_buf(),
            time: 0.0,
            playing: true,
            speed: 1.0,
            warned,
        }
    }

    /// The tracks skipped with a warning so far, by index: those naming an entity, component
    /// or field that is not there, or keyed with values that do not fit it.
    pub fn skipped(&self) -> Vec<usize> {
        self.warned
            .iter()
            .enumerate()
            .filter(|(_, warned)| **warned)
            .map(|(track, _)| track)
            .collect()
    }

    /// Moves the clock on by `delta` seconds: looping clips wrap, the rest stop at the end.
    pub fn advance(&mut self, delta: f32) {
        if !self.playing {
            return;
        }
        let duration = self.clip.duration();
        self.time += delta * self.speed;
        if duration <= 0.0 {
            self.time = 0.0;
            return;
        }
        if self.clip.looping {
            self.time = self.time.rem_euclid(duration);
        } else if self.time >= duration {
            self.time = duration;
            self.playing = false;
        } else if self.time < 0.0 {
            self.time = 0.0;
            self.playing = false;
        }
    }
}

/// The clip with each track's keys in time order (stable, so keys at one time keep theirs).
pub fn sorted(mut clip: PropertyClip) -> PropertyClip {
    for track in &mut clip.tracks {
        track.keys.sort_by(|a, b| a.time.total_cmp(&b.time));
    }
    clip
}

/// `a` blended `f` of the way to `b`: numbers and vectors in a line, quaternions on the sphere
/// (the shorter way), integers rounded; everything else holds `a` until `f` reaches 1.
pub fn interpolate(a: &PropertyValue, b: &PropertyValue, f: f32) -> PropertyValue {
    use PropertyValue as V;
    let mix = |x: f32, y: f32| x + (y - x) * f;
    let mix_n =
        |x: &[f32], y: &[f32]| -> Vec<f32> { x.iter().zip(y).map(|(x, y)| mix(*x, *y)).collect() };
    match (a, b) {
        (V::F32(x), V::F32(y)) => V::F32(mix(*x, *y)),
        (V::F64(x), V::F64(y)) => V::F64(x + (y - x) * f64::from(f)),
        (V::I32(x), V::I32(y)) => V::I32(mix(*x as f32, *y as f32).round() as i32),
        (V::U32(x), V::U32(y)) => V::U32(mix(*x as f32, *y as f32).round().max(0.0) as u32),
        (V::Vec2(x), V::Vec2(y)) => V::Vec2(mix_n(x, y).try_into().expect("two")),
        (V::Vec3(x), V::Vec3(y)) => V::Vec3(mix_n(x, y).try_into().expect("three")),
        (V::Vec4(x), V::Vec4(y)) => V::Vec4(mix_n(x, y).try_into().expect("four")),
        (V::Color(x), V::Color(y)) => V::Color(mix_n(x, y).try_into().expect("four")),
        (V::Quat(x), V::Quat(y)) => {
            let (q0, q1) = (
                ackee_core::math::Quat::from_array(*x).normalize(),
                ackee_core::math::Quat::from_array(*y).normalize(),
            );
            V::Quat(q0.slerp(q1, f).normalize().to_array())
        }
        _ if f >= 1.0 => b.clone(),
        _ => a.clone(),
    }
}

/// A track's value at `time`, its keys converted to `ty`: the first key's before it, the
/// last's after. `None` without keys, or when a key does not fit the field.
pub fn evaluate(track: &PropertyTrack, time: f32, ty: &TypeDesc) -> Option<PropertyValue> {
    let keys = &track.keys;
    let first = keys.first()?;
    if keys.len() == 1 || time <= first.time {
        return first.value.to_value(ty);
    }
    let last = keys.last().expect("not empty");
    if time >= last.time {
        return last.value.to_value(ty);
    }
    // The last key at or before `time`.
    let i = keys.partition_point(|k| k.time <= time).saturating_sub(1);
    let (a, b) = (&keys[i], &keys[i + 1]);
    // A time on a key reads the key itself, bit for bit, rather than the blend's start: what
    // makes a recorded take (Phase 81d), keyed every tick, play back exactly -- a rotation
    // blended from itself would come back renormalised. A curve ease is left to its curve,
    // which need not start at the key.
    if time == a.time && !matches!(a.ease, Ease::Curve(_)) {
        return a.value.to_value(ty);
    }
    let gap = b.time - a.time;
    let f = if gap > 0.0 {
        (time - a.time) / gap
    } else {
        1.0
    };
    let (from, to) = (a.value.to_value(ty)?, b.value.to_value(ty)?);
    Some(interpolate(&from, &to, a.ease.apply(f)))
}

/// The entity a track's `target` names under `root`: children by name, `/` between them.
pub fn find_target(world: &World, root: Entity, path: &str) -> Option<Entity> {
    path.split('/')
        .filter(|part| !part.is_empty())
        .try_fold(root, |entity, name| {
            hierarchy::children(world, entity)
                .iter()
                .copied()
                .find(|&child| world.get::<Name>(child).is_some_and(|n| n.0 == name))
        })
}

/// The type of a component's field on an entity: a gameplay component's through the script
/// host, else an engine component's.
pub fn field_type(
    world: &World,
    host: Option<&ScriptHost>,
    entity: Entity,
    component: &str,
    field: &str,
) -> Option<TypeDesc> {
    if let Some(ty) = host.and_then(|h| h.field_type(world, entity, component, field)) {
        return Some(ty);
    }
    let registry = world.resource::<EngineComponents>()?;
    let entry = registry.get(component)?;
    (entry.get)(world, entity)?;
    Some(entry.field(field)?.ty.clone())
}

/// Reads a component's field on an entity, gameplay or engine.
pub fn read_field(
    world: &World,
    host: Option<&ScriptHost>,
    entity: Entity,
    component: &str,
    field: &str,
) -> Option<PropertyValue> {
    if let Some(host) = host
        && host.field_type(world, entity, component, field).is_some()
    {
        return host.read_field(world, entity, component, field);
    }
    world
        .resource::<EngineComponents>()?
        .get_field(world, entity, component, field)
}

/// Writes a component's field on an entity, gameplay or engine.
pub fn write_field(
    world: &mut World,
    host: Option<&ScriptHost>,
    entity: Entity,
    component: &str,
    field: &str,
    value: PropertyValue,
) -> Result<(), String> {
    if let Some(host) = host
        && host.field_type(world, entity, component, field).is_some()
    {
        return host
            .write_field(world, entity, component, field, value)
            .map_err(|e| e.to_string());
    }
    // A transform's parts are written as they are (Phase 81d). Through the reflected mirror
    // every write renormalises the rotation -- a translation's too -- which moves a recorded
    // take's rotations by a bit and stops it playing back exactly; a rotation that is not of
    // unit length is still normalised.
    if component == "Transform"
        && let Some(transform) = world.get_mut::<ackee_scene::Transform>(entity)
    {
        use ackee_core::math::{Quat, Vec3};
        match (field, &value) {
            ("translation", PropertyValue::Vec3(v)) => {
                transform.translation = Vec3::from_array(*v);
                return Ok(());
            }
            ("scale", PropertyValue::Vec3(v)) => {
                transform.scale = Vec3::from_array(*v);
                return Ok(());
            }
            ("rotation", PropertyValue::Quat(q)) => {
                let q = Quat::from_array(*q);
                transform.rotation = match (q.length_squared() - 1.0).abs() <= 1e-5 {
                    true => q,
                    false => q.normalize(),
                };
                return Ok(());
            }
            _ => {}
        }
    }
    let registry = world
        .resource::<EngineComponents>()
        .cloned()
        .ok_or("no engine components")?;
    registry.set_field(world, entity, component, field, value)
}

/// Applies every track of `clip` at `time` to `root` and its children. Tracks that cannot be
/// applied are returned by index with the reason, for the caller to say once.
pub fn apply_clip(
    world: &mut World,
    host: Option<&ScriptHost>,
    root: Entity,
    clip: &PropertyClip,
    time: f32,
) -> Vec<(usize, String)> {
    let mut failed = Vec::new();
    for (i, track) in clip.tracks.iter().enumerate() {
        let result = (|| {
            let target = find_target(world, root, &track.target)
                .ok_or_else(|| format!("no entity `{}`", track.target))?;
            let ty = field_type(world, host, target, &track.component, &track.field)
                .ok_or_else(|| format!("no field `{}.{}`", track.component, track.field))?;
            let value = evaluate(track, time, &ty).ok_or_else(|| {
                format!(
                    "a key of `{}.{}` does not fit it",
                    track.component, track.field
                )
            })?;
            write_field(world, host, target, &track.component, &track.field, value)
        })();
        if let Err(reason) = result {
            failed.push((i, reason));
        }
    }
    failed
}

/// Fixed update: moves every property animator's clock on by the fixed step and writes its
/// tracks.
pub fn animate_properties(world: &mut World) {
    let step = world
        .resource::<ackee_core::FixedTime>()
        .map_or(0.0, ackee_core::FixedTime::step_secs);
    let animators: Vec<Entity> = world
        .query_filtered::<Entity, ackee_ecs::With<PropertyAnimator>>()
        .collect();
    if animators.is_empty() {
        return;
    }
    let host = world.remove_resource::<ScriptHost>();
    for entity in animators {
        let Some(animator) = world.get_mut::<PropertyAnimator>(entity) else {
            continue;
        };
        let was_playing = animator.playing;
        animator.advance(step);
        if !was_playing {
            continue;
        }
        let (clip, time) = (animator.clip.clone(), animator.time);
        let failed = apply_clip(world, host.as_ref(), entity, &clip, time);
        if failed.is_empty() {
            continue;
        }
        let Some(animator) = world.get_mut::<PropertyAnimator>(entity) else {
            continue;
        };
        for (track, reason) in failed {
            if let Some(warned) = animator.warned.get_mut(track)
                && !*warned
            {
                *warned = true;
                ackee_core::log::warn!(
                    clip = %animator.path.display(),
                    track,
                    %reason,
                    "a property track is skipped"
                );
            }
        }
    }
    if let Some(host) = host {
        world.insert_resource(host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_scene::format::{Ease, PropertyKey, PropertyLiteral};

    fn track(keys: &[(f32, f64, Ease)]) -> PropertyTrack {
        PropertyTrack {
            target: String::new(),
            component: "PointLight".into(),
            field: "intensity".into(),
            keys: keys
                .iter()
                .map(|(time, value, ease)| PropertyKey {
                    time: *time,
                    value: PropertyLiteral::Number(*value),
                    ease: ease.clone(),
                })
                .collect(),
            window: None,
        }
    }

    #[test]
    fn keys_blend_and_ease() {
        let t = track(&[
            (0.0, 0.0, Ease::Linear),
            (1.0, 10.0, Ease::Step),
            (2.0, 20.0, Ease::Smooth),
            (3.0, 0.0, Ease::Linear),
        ]);
        let at = |time| match evaluate(&t, time, &TypeDesc::F32) {
            Some(PropertyValue::F32(v)) => v,
            other => panic!("{other:?}"),
        };
        assert_eq!(at(-1.0), 0.0, "the first key before it");
        assert_eq!(at(0.5), 5.0);
        assert_eq!(at(1.5), 10.0, "a step holds");
        assert_eq!(at(2.0), 20.0);
        assert!(
            (at(2.25) - 20.0 * (1.0 - 0.15625)).abs() < 1e-4,
            "smoothstep"
        );
        assert_eq!(at(9.0), 0.0, "the last key after it");
        // A key that does not fit the field is no value.
        assert_eq!(evaluate(&t, 0.5, &TypeDesc::Vec3), None);
    }

    #[test]
    fn values_blend_by_kind() {
        use PropertyValue as V;
        assert_eq!(
            interpolate(&V::Vec3([0.0; 3]), &V::Vec3([2.0, 4.0, 6.0]), 0.5),
            V::Vec3([1.0, 2.0, 3.0])
        );
        assert_eq!(interpolate(&V::I32(0), &V::I32(3), 0.5), V::I32(2));
        assert_eq!(
            interpolate(&V::Bool(false), &V::Bool(true), 0.99),
            V::Bool(false)
        );
        assert_eq!(
            interpolate(&V::Bool(false), &V::Bool(true), 1.0),
            V::Bool(true)
        );
        let half = ackee_core::math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_4);
        let V::Quat(q) = interpolate(
            &V::Quat([0.0, 0.0, 0.0, 1.0]),
            &V::Quat(
                ackee_core::math::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2).to_array(),
            ),
            0.5,
        ) else {
            panic!()
        };
        assert!(ackee_core::math::Quat::from_array(q).abs_diff_eq(half, 1e-5));
    }

    #[test]
    fn clocks_loop_or_stop() {
        let clip = PropertyClip {
            tracks: vec![track(&[(0.0, 0.0, Ease::Linear), (2.0, 1.0, Ease::Linear)])],
            ..Default::default()
        };
        let mut once = PropertyAnimator::new(clip.clone(), Path::new("a.propclip.ron"));
        once.advance(1.5);
        once.advance(1.5);
        assert_eq!((once.time, once.playing), (2.0, false));
        let mut looping = PropertyAnimator::new(
            PropertyClip {
                looping: true,
                ..clip
            },
            Path::new("b.propclip.ron"),
        );
        looping.advance(2.5);
        assert!((looping.time - 0.5).abs() < 1e-6 && looping.playing);
    }
}
