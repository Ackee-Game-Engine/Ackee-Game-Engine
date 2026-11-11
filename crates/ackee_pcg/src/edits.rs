//! Hand edits to generated output that survive regeneration (Phase 79c).
//!
//! Every placed instance carries the key of the point it stands on ([`crate::random::key`]):
//! made from the cell, the source node's id and the point's place among that node's points,
//! not from where the point is in the graph's output. A key therefore names the same instance
//! after the graph is regenerated, as long as its source still makes that point. A hand edit
//! ([`ProceduralEdit`]) names its instance by key: removed, or moved to a transform of its own.
//!
//! In the editor the output is written as children of the volume's entity, each named
//! `<stem>#<key>` ([`child_name`]). Before a regeneration, [`harvest`] compares those
//! children with what the last generation wrote: a child missing is a removal, a child whose
//! transform differs is a move. [`apply`] then puts the edits over the new output. Edits whose
//! key the new output no longer has are kept (and reported), so a graph changed and changed
//! back finds them again.

use std::collections::{BTreeMap, BTreeSet};

pub use ackee_scene::format::ProceduralEdit;

use crate::graph::Place;
use crate::points::Instance;

/// An instance as it goes into a scene: a transform relative to the volume's entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub key: u64,
    pub place: Place,
    pub translation: [f32; 3],
    /// Euler angles in degrees.
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    /// A hand edit moved it.
    pub edited: bool,
}

impl Placed {
    /// An instance relative to `origin` (the volume's entity).
    pub fn from_instance(instance: &Instance, origin: [f32; 3]) -> Self {
        Self {
            key: instance.key,
            place: instance.place.clone(),
            translation: [
                instance.position[0] - origin[0],
                instance.position[1] - origin[1],
                instance.position[2] - origin[2],
            ],
            rotation: instance.euler_degrees(),
            scale: [instance.scale; 3],
            edited: false,
        }
    }

    fn same_transform(&self, translation: [f32; 3], rotation: [f32; 3], scale: [f32; 3]) -> bool {
        let close = |a: [f32; 3], b: [f32; 3], by: f32| (0..3).all(|i| (a[i] - b[i]).abs() <= by);
        close(self.translation, translation, 1e-4)
            && close(self.rotation, rotation, 1e-3)
            && close(self.scale, scale, 1e-5)
    }
}

/// What [`apply`] gives: the instances to place, and the edits whose key was not generated.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Applied {
    pub placed: Vec<Placed>,
    pub orphaned: Vec<u64>,
}

/// The generated instances with the hand edits over them.
pub fn apply(generated: &[Placed], edits: &[ProceduralEdit]) -> Applied {
    let by_key: BTreeMap<u64, &ProceduralEdit> = edits.iter().map(|e| (e.key(), e)).collect();
    let mut seen = BTreeSet::new();
    let mut placed = Vec::with_capacity(generated.len());
    for instance in generated {
        seen.insert(instance.key);
        match by_key.get(&instance.key) {
            Some(ProceduralEdit::Removed(_)) => {}
            Some(ProceduralEdit::Moved {
                translation,
                rotation,
                scale,
                ..
            }) => placed.push(Placed {
                translation: *translation,
                rotation: *rotation,
                scale: *scale,
                edited: true,
                ..instance.clone()
            }),
            None => placed.push(instance.clone()),
        }
    }
    let orphaned = edits
        .iter()
        .map(ProceduralEdit::key)
        .filter(|k| !seen.contains(k))
        .collect();
    Applied { placed, orphaned }
}

/// A child of the volume as the scene has it now: its key and transform.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Current {
    pub key: u64,
    pub translation: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

/// The edits the scene's children say were made, against what the last generation made
/// (`generated`, before any edits): a generated instance with no child is removed, a child
/// whose transform is not the generated one is moved. Earlier edits whose key the last
/// generation did not make are kept, so they are found again if their point comes back.
pub fn harvest(
    generated: &[Placed],
    current: &[Current],
    earlier: &[ProceduralEdit],
) -> Vec<ProceduralEdit> {
    let now: BTreeMap<u64, &Current> = current.iter().map(|c| (c.key, c)).collect();
    let made: BTreeSet<u64> = generated.iter().map(|g| g.key).collect();
    let mut edits: Vec<ProceduralEdit> = earlier
        .iter()
        .filter(|e| !made.contains(&e.key()))
        .cloned()
        .collect();
    for instance in generated {
        match now.get(&instance.key) {
            None => edits.push(ProceduralEdit::Removed(instance.key)),
            Some(c) if !instance.same_transform(c.translation, c.rotation, c.scale) => {
                edits.push(ProceduralEdit::Moved {
                    key: instance.key,
                    translation: c.translation,
                    rotation: c.rotation,
                    scale: c.scale,
                })
            }
            Some(_) => {}
        }
    }
    edits.sort_by_key(ProceduralEdit::key);
    edits
}

/// The name a generated child is written with: its prefab's or model's file stem and its key.
pub fn child_name(place: &Place, key: u64) -> String {
    let path = place.path();
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = file
        .split('.')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("Instance");
    format!("{stem}#{key:016x}")
}

/// The key in a generated child's name, if it is one.
pub fn key_of_name(name: &str) -> Option<u64> {
    let (_, hex) = name.rsplit_once('#')?;
    (hex.len() == 16)
        .then(|| u64::from_str_radix(hex, 16).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn placed(key: u64, x: f32) -> Placed {
        Placed {
            key,
            place: Place::Prefab("prefabs/tree.prefab.ron".into()),
            translation: [x, 0.0, 0.0],
            rotation: [0.0; 3],
            scale: [1.0; 3],
            edited: false,
        }
    }

    #[test]
    fn names_carry_their_key() {
        let name = child_name(&Place::Prefab("prefabs/oak.prefab.ron".into()), 0xab);
        assert_eq!(name, "oak#00000000000000ab");
        assert_eq!(key_of_name(&name), Some(0xab));
        assert_eq!(key_of_name("oak"), None);
        assert_eq!(key_of_name("oak#12"), None);
    }

    #[test]
    fn edits_are_harvested_and_applied() {
        let generated = vec![placed(1, 0.0), placed(2, 1.0), placed(3, 2.0)];
        let current = [
            Current {
                key: 1,
                translation: [0.0; 3],
                rotation: [0.0; 3],
                scale: [1.0; 3],
            },
            Current {
                key: 3,
                translation: [9.0, 0.0, 0.0],
                rotation: [0.0; 3],
                scale: [1.0; 3],
            },
        ];
        let earlier = [ProceduralEdit::Removed(77)];
        let edits = harvest(&generated, &current, &earlier);
        assert_eq!(edits.len(), 3, "{edits:?}");
        let applied = apply(&generated, &edits);
        assert_eq!(applied.placed.len(), 2);
        assert_eq!(applied.placed[1].translation, [9.0, 0.0, 0.0]);
        assert!(applied.placed[1].edited);
        assert_eq!(applied.orphaned, vec![77]);
    }
}
