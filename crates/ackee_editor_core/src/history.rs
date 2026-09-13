//! Undo and redo. Every change to a scene document is an [`Edit`] that knows how to
//! reverse itself (the command pattern, with before/after values).

use std::collections::BTreeMap;

use ackee_engine::scene::format::{EntityDesc, EnvironmentDesc, SceneFile};

/// One reversible change to a scene.
// Edits are made at interaction speed and kept in a bounded history, so their size doesn't
// matter; boxing the descriptions would only add noise at every use.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Replaces the entity at `index`.
    Entity {
        index: usize,
        before: EntityDesc,
        after: EntityDesc,
    },
    /// Inserts an entity at `index`.
    Insert { index: usize, entity: EntityDesc },
    /// Removes the entity at `index` (which was `entity`).
    Remove { index: usize, entity: EntityDesc },
    /// Moves an entity from one position in the list to another.
    Move { from: usize, to: usize },
    Environment {
        before: EnvironmentDesc,
        after: EnvironmentDesc,
    },
    Globals {
        before: BTreeMap<String, f64>,
        after: BTreeMap<String, f64>,
    },
}

impl Edit {
    pub fn inverse(&self) -> Self {
        match self.clone() {
            Self::Entity {
                index,
                before,
                after,
            } => Self::Entity {
                index,
                before: after,
                after: before,
            },
            Self::Insert { index, entity } => Self::Remove { index, entity },
            Self::Remove { index, entity } => Self::Insert { index, entity },
            Self::Move { from, to } => Self::Move { from: to, to: from },
            Self::Environment { before, after } => Self::Environment {
                before: after,
                after: before,
            },
            Self::Globals { before, after } => Self::Globals {
                before: after,
                after: before,
            },
        }
    }

    /// Applies the edit to a scene. Fails (changing nothing) if the scene doesn't match the
    /// edit's expectations, such as an index out of range.
    pub fn apply(&self, scene: &mut SceneFile) -> Result<(), String> {
        let count = scene.entities.len();
        let out_of_range =
            |index: usize| format!("entity index {index} is out of range ({count} entities)");
        match self {
            Self::Entity { index, after, .. } => {
                *scene
                    .entities
                    .get_mut(*index)
                    .ok_or_else(|| out_of_range(*index))? = after.clone();
            }
            Self::Insert { index, entity } => {
                if *index > count {
                    return Err(out_of_range(*index));
                }
                scene.entities.insert(*index, entity.clone());
            }
            Self::Remove { index, .. } => {
                if *index >= count {
                    return Err(out_of_range(*index));
                }
                scene.entities.remove(*index);
            }
            Self::Move { from, to } => {
                if *from >= count || *to >= count {
                    return Err(out_of_range((*from).max(*to)));
                }
                let entity = scene.entities.remove(*from);
                scene.entities.insert(*to, entity);
            }
            Self::Environment { after, .. } => scene.environment = *after,
            Self::Globals { after, .. } => scene.globals.clone_from(after),
        }
        Ok(())
    }

    /// Whether the edit changes nothing.
    pub fn is_noop(&self) -> bool {
        match self {
            Self::Entity { before, after, .. } => before == after,
            Self::Move { from, to } => from == to,
            Self::Environment { before, after } => before == after,
            Self::Globals { before, after } => before == after,
            Self::Insert { .. } | Self::Remove { .. } => false,
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    edit: Edit,
    label: String,
    /// Consecutive edits with the same key (like the frames of one gizmo drag) merge into
    /// one undo step, until the history is sealed.
    merge_key: Option<String>,
    id: u64,
}

/// Undo and redo stacks for one document.
#[derive(Debug, Clone)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    next_id: u64,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::with_limit(500)
    }
}

impl History {
    pub fn with_limit(limit: usize) -> Self {
        Self {
            undo: Vec::new(),
            redo: Vec::new(),
            next_id: 1,
            limit: limit.max(1),
        }
    }

    /// Records an edit that has already been applied.
    pub fn push(&mut self, edit: Edit, label: impl Into<String>, merge_key: Option<String>) {
        self.redo.clear();
        let id = self.next_id;
        self.next_id += 1;
        if let (Some(key), Some(top)) = (&merge_key, self.undo.last_mut())
            && top.merge_key.as_ref() == Some(key)
            && let (
                Edit::Entity {
                    index: top_index,
                    after: top_after,
                    ..
                },
                Edit::Entity { index, after, .. },
            ) = (&mut top.edit, &edit)
            && top_index == index
        {
            *top_after = after.clone();
            top.id = id;
            return;
        }
        self.undo.push(Entry {
            edit,
            label: label.into(),
            merge_key,
            id,
        });
        if self.undo.len() > self.limit {
            self.undo.remove(0);
        }
    }

    /// Ends merging: the next edit starts a new undo step even if its key matches.
    pub fn seal(&mut self) {
        if let Some(top) = self.undo.last_mut() {
            top.merge_key = None;
        }
    }

    /// Pops the last edit and returns what to apply to undo it.
    pub fn undo(&mut self) -> Option<Edit> {
        let entry = self.undo.pop()?;
        let inverse = entry.edit.inverse();
        self.redo.push(Entry {
            merge_key: None,
            ..entry
        });
        Some(inverse)
    }

    /// Re-applies the last undone edit, returning it.
    pub fn redo(&mut self) -> Option<Edit> {
        let entry = self.redo.pop()?;
        let edit = entry.edit.clone();
        self.undo.push(entry);
        Some(edit)
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// Identifies the current state; equal ids mean equal documents (for "unsaved changes").
    pub fn state_id(&self) -> u64 {
        self.undo.last().map_or(0, |e| e.id)
    }

    /// Labels of the undo stack, oldest first.
    pub fn undo_labels(&self) -> impl Iterator<Item = &str> {
        self.undo.iter().map(|e| e.label.as_str())
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> EntityDesc {
        EntityDesc {
            name: Some(name.into()),
            ..Default::default()
        }
    }

    fn names(scene: &SceneFile) -> Vec<&str> {
        scene
            .entities
            .iter()
            .map(|e| e.name.as_deref().unwrap_or("?"))
            .collect()
    }

    /// Applies and records an edit, like the editor does.
    fn perform(scene: &mut SceneFile, history: &mut History, edit: Edit, key: Option<&str>) {
        edit.apply(scene).unwrap();
        history.push(edit, "test", key.map(String::from));
    }

    #[test]
    fn edits_invert() {
        let mut scene = SceneFile {
            entities: vec![named("a"), named("b"), named("c")],
            ..Default::default()
        };
        let original = scene.clone();
        let edits = [
            Edit::Entity {
                index: 1,
                before: named("b"),
                after: named("B"),
            },
            Edit::Insert {
                index: 3,
                entity: named("d"),
            },
            Edit::Remove {
                index: 0,
                entity: named("a"),
            },
            Edit::Move { from: 0, to: 2 },
            Edit::Environment {
                before: Default::default(),
                after: EnvironmentDesc {
                    exposure: 2.0,
                    ..Default::default()
                },
            },
            Edit::Globals {
                before: Default::default(),
                after: [("score".to_string(), 3.0)].into(),
            },
        ];
        for edit in &edits {
            edit.apply(&mut scene).unwrap();
        }
        assert_eq!(names(&scene), ["c", "d", "B"]);
        for edit in edits.iter().rev() {
            edit.inverse().apply(&mut scene).unwrap();
        }
        assert_eq!(scene, original);

        let bad = Edit::Remove {
            index: 9,
            entity: named("x"),
        };
        assert!(bad.apply(&mut scene).is_err());
        assert_eq!(scene, original, "failed edits change nothing");
    }

    #[test]
    fn undo_redo_and_merging() {
        let mut scene = SceneFile {
            entities: vec![named("a")],
            ..Default::default()
        };
        let mut history = History::default();
        assert_eq!(history.state_id(), 0);

        // A drag: three frames merge into one step.
        for (i, name) in ["a1", "a2", "a3"].iter().enumerate() {
            let before = scene.entities[0].clone();
            perform(
                &mut scene,
                &mut history,
                Edit::Entity {
                    index: 0,
                    before,
                    after: named(name),
                },
                Some("drag"),
            );
            assert_eq!(history.undo_labels().count(), 1, "frame {i}");
        }
        let after_drag = history.state_id();
        history.seal();
        // A second drag with the same key is a new step.
        let before = scene.entities[0].clone();
        perform(
            &mut scene,
            &mut history,
            Edit::Entity {
                index: 0,
                before,
                after: named("b"),
            },
            Some("drag"),
        );
        assert_eq!(history.undo_labels().count(), 2);
        assert_ne!(history.state_id(), after_drag);

        history.undo().unwrap().apply(&mut scene).unwrap();
        assert_eq!(names(&scene), ["a3"]);
        assert_eq!(history.state_id(), after_drag, "back to the same state");
        history.undo().unwrap().apply(&mut scene).unwrap();
        assert_eq!(names(&scene), ["a"], "the whole drag undoes at once");
        assert!(history.undo().is_none());

        history.redo().unwrap().apply(&mut scene).unwrap();
        assert_eq!(names(&scene), ["a3"]);
        assert_eq!(history.state_id(), after_drag);

        // A new edit clears the redo stack.
        perform(
            &mut scene,
            &mut history,
            Edit::Insert {
                index: 1,
                entity: named("c"),
            },
            None,
        );
        assert!(history.redo().is_none());
        assert_eq!(history.redo_label(), None);
        assert_eq!(history.undo_label(), Some("test"));
    }

    #[test]
    fn history_is_bounded() {
        let mut history = History::with_limit(3);
        for i in 0..10 {
            history.push(Edit::Move { from: i, to: i + 1 }, format!("move {i}"), None);
        }
        assert_eq!(
            history.undo_labels().collect::<Vec<_>>(),
            ["move 7", "move 8", "move 9"]
        );
        assert!(Edit::Move { from: 1, to: 1 }.is_noop());
    }
}
