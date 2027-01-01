//! Undo and redo. Every change to a scene document is an [`Edit`] that knows how to
//! reverse itself (the command pattern, with before/after values).
//!
//! Entities are addressed by [`EntityPath`]: the index among the scene's top-level
//! entities, then the index among each parent's `children`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use ackee_engine::scene::format::{EntityDesc, EnvironmentDesc, PropertyLiteral, SceneFile};

/// A scene's module resource values: resource, then field.
pub type SceneResources = BTreeMap<String, BTreeMap<String, PropertyLiteral>>;

/// Where an entity is in a scene document: `[top-level index, child index, ...]`.
pub type EntityPath = Vec<usize>;

/// One reversible change to a scene.
// Edits are made at interaction speed and kept in a bounded history, so their size doesn't
// matter; boxing the descriptions would only add noise at every use.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Replaces the entity at `path` (with its children).
    Entity {
        path: EntityPath,
        before: EntityDesc,
        after: EntityDesc,
    },
    /// Inserts an entity (with its children) so that it ends up at `path`.
    Insert {
        path: EntityPath,
        entity: EntityDesc,
    },
    /// Removes the entity at `path` (which was `entity`, with its children).
    Remove {
        path: EntityPath,
        entity: EntityDesc,
    },
    /// Removes the entity at `from`, then inserts it at `to`. `to` is a path in the scene
    /// as it is after the removal.
    Move { from: EntityPath, to: EntityPath },
    Environment {
        before: EnvironmentDesc,
        after: EnvironmentDesc,
    },
    Globals {
        before: BTreeMap<String, f64>,
        after: BTreeMap<String, f64>,
    },
    /// The rules the scene switches (ADR 0156), by name.
    Rules {
        before: BTreeMap<String, bool>,
        after: BTreeMap<String, bool>,
    },
    /// The scene's rules file (ADR 0159), by path.
    RulesFile {
        before: Option<String>,
        after: Option<String>,
    },
    /// The values the scene starts module resources at (Phase 26), by resource and field.
    Resources {
        before: SceneResources,
        after: SceneResources,
    },
    /// Writes (`after`) or removes (`None`) a file under the asset directory: an asset edited
    /// alongside the scene, such as a ragdoll. The scene itself doesn't change.
    File {
        path: PathBuf,
        before: Option<String>,
        after: Option<String>,
    },
    /// Replaces a graph asset open in a graph document (`crate::graph_editor`): the whole
    /// asset before and after, which is small next to the scene.
    Graph {
        path: PathBuf,
        before: Box<ackee_engine::graph::GraphAsset>,
        after: Box<ackee_engine::graph::GraphAsset>,
    },
    /// Replaces the recipe open in a character creator session
    /// (`crate::character_creator`): the whole recipe before and after, which is a few
    /// hundred bytes and simpler to reason about than a diff of sliders.
    Recipe {
        path: PathBuf,
        before: Box<ackee_character::CharacterRecipe>,
        after: Box<ackee_character::CharacterRecipe>,
    },
    /// Changes a rectangle of one terrain tile (a brush stroke's share of that tile, or an
    /// import): heights, splat weights, holes and density inside `rect`, and the tile's trees
    /// when the stroke changed them. `terrain` is the manifest's path in the asset directory.
    /// The terrain changes in the editor's memory; saving the scene writes its changed tiles.
    TerrainPatch {
        terrain: PathBuf,
        tile: (u32, u32),
        rect: ackee_engine::terrain::TileRect,
        before: crate::terrain::TerrainPatchData,
        after: crate::terrain::TerrainPatchData,
    },
    /// Replaces a terrain's layer stack (Phase 51a): its layers, their settings and which
    /// painted deltas they name. The deltas themselves are files named by their content, so
    /// the stack value alone says what the terrain is; the tiles it rebuilt are
    /// [`Edit::TerrainPatch`]es beside this one.
    TerrainStack {
        terrain: PathBuf,
        before: Vec<ackee_engine::terrain::StackLayer>,
        after: Vec<ackee_engine::terrain::StackLayer>,
    },
    /// Files an import brought into the asset directory (`crate::import`). With `present`
    /// the files are there: applying it imports again from the recorded sources. Without, it
    /// takes them away, putting back whatever the import wrote over. The scene itself doesn't
    /// change; an entity placed from the import is an [`Edit::Insert`] beside this one.
    Import {
        record: std::sync::Arc<crate::import::ImportRecord>,
        present: bool,
    },
    /// Moves a file under the asset directory from `from` to `to` (Phase 73a): one file of a
    /// rename or a move, whatever it holds, text or not. The scene itself doesn't change.
    Rename { from: PathBuf, to: PathBuf },
    /// Several edits applied in order, undone as one step.
    Batch(Vec<Edit>),
}

/// The list that holds the entity at `path`, and its index there.
fn slot<'a>(
    scene: &'a mut SceneFile,
    path: &[usize],
) -> Result<(&'a mut Vec<EntityDesc>, usize), String> {
    let (&last, parents) = path.split_last().ok_or("empty entity path")?;
    let mut list = &mut scene.entities;
    for (depth, &index) in parents.iter().enumerate() {
        list = &mut list
            .get_mut(index)
            .ok_or_else(|| out_of_range(&path[..=depth]))?
            .children;
    }
    Ok((list, last))
}

fn out_of_range(path: &[usize]) -> String {
    format!("no entity at {path:?}")
}

/// The entity at `path`.
pub fn entity_at<'a>(scene: &'a SceneFile, path: &[usize]) -> Option<&'a EntityDesc> {
    let (&first, rest) = path.split_first()?;
    let mut entity = scene.entities.get(first)?;
    for &index in rest {
        entity = entity.children.get(index)?;
    }
    Some(entity)
}

/// Where `path` is after the entity at `removed` (and its children) is taken out: `None` if
/// `path` was inside it.
pub fn path_after_removal(path: &[usize], removed: &[usize]) -> Option<EntityPath> {
    if path.starts_with(removed) {
        return None;
    }
    let mut path = path.to_vec();
    let depth = removed.len() - 1;
    if path.len() > depth && path[..depth] == removed[..depth] && path[depth] > removed[depth] {
        path[depth] -= 1;
    }
    Some(path)
}

impl Edit {
    pub fn inverse(&self) -> Self {
        match self.clone() {
            Self::Entity {
                path,
                before,
                after,
            } => Self::Entity {
                path,
                before: after,
                after: before,
            },
            Self::Insert { path, entity } => Self::Remove { path, entity },
            Self::Remove { path, entity } => Self::Insert { path, entity },
            Self::Move { from, to } => Self::Move { from: to, to: from },
            Self::Environment { before, after } => Self::Environment {
                before: after,
                after: before,
            },
            Self::Globals { before, after } => Self::Globals {
                before: after,
                after: before,
            },
            Self::Rules { before, after } => Self::Rules {
                before: after,
                after: before,
            },
            Self::RulesFile { before, after } => Self::RulesFile {
                before: after,
                after: before,
            },
            Self::Resources { before, after } => Self::Resources {
                before: after,
                after: before,
            },
            Self::File {
                path,
                before,
                after,
            } => Self::File {
                path,
                before: after,
                after: before,
            },
            Self::Graph {
                path,
                before,
                after,
            } => Self::Graph {
                path,
                before: after,
                after: before,
            },
            Self::Recipe {
                path,
                before,
                after,
            } => Self::Recipe {
                path,
                before: after,
                after: before,
            },
            Self::TerrainPatch {
                terrain,
                tile,
                rect,
                before,
                after,
            } => Self::TerrainPatch {
                terrain,
                tile,
                rect,
                before: after,
                after: before,
            },
            Self::TerrainStack {
                terrain,
                before,
                after,
            } => Self::TerrainStack {
                terrain,
                before: after,
                after: before,
            },
            Self::Import { record, present } => Self::Import {
                record,
                present: !present,
            },
            Self::Rename { from, to } => Self::Rename { from: to, to: from },
            Self::Batch(edits) => Self::Batch(edits.iter().rev().map(Self::inverse).collect()),
        }
    }

    /// Applies the edit to a scene. Fails (changing nothing) if the scene doesn't match the
    /// edit's expectations, such as a path that doesn't exist.
    pub fn apply(&self, scene: &mut SceneFile) -> Result<(), String> {
        match self {
            Self::Entity { path, after, .. } => {
                let (list, index) = slot(scene, path)?;
                *list.get_mut(index).ok_or_else(|| out_of_range(path))? = after.clone();
            }
            Self::Insert { path, entity } => {
                let (list, index) = slot(scene, path)?;
                if index > list.len() {
                    return Err(out_of_range(path));
                }
                list.insert(index, entity.clone());
            }
            Self::Remove { path, .. } => {
                let (list, index) = slot(scene, path)?;
                if index >= list.len() {
                    return Err(out_of_range(path));
                }
                list.remove(index);
            }
            Self::Move { from, to } => {
                let (list, index) = slot(scene, from)?;
                if index >= list.len() {
                    return Err(out_of_range(from));
                }
                let entity = list.remove(index);
                let inserted = slot(scene, to).and_then(|(list, index)| {
                    if index > list.len() {
                        return Err(out_of_range(to));
                    }
                    list.insert(index, entity.clone());
                    Ok(())
                });
                if let Err(error) = inserted {
                    let (list, index) = slot(scene, from).expect("the path existed");
                    list.insert(index, entity);
                    return Err(error);
                }
            }
            Self::Environment { after, .. } => scene.environment = after.clone(),
            Self::Globals { after, .. } => scene.globals.clone_from(after),
            Self::Rules { after, .. } => scene.rules.clone_from(after),
            Self::RulesFile { after, .. } => scene.rules_file.clone_from(after),
            Self::Resources { after, .. } => scene.resources.clone_from(after),
            // Files are written by the editor, which knows the asset directory; graph and
            // recipe edits belong to their own documents, and terrain patches to the
            // editor's terrains.
            Self::File { .. }
            | Self::Import { .. }
            | Self::Rename { .. }
            | Self::Graph { .. }
            | Self::Recipe { .. }
            | Self::TerrainPatch { .. }
            | Self::TerrainStack { .. } => {}
            Self::Batch(edits) => {
                for (done, edit) in edits.iter().enumerate() {
                    if let Err(error) = edit.apply(scene) {
                        for applied in edits[..done].iter().rev() {
                            applied
                                .inverse()
                                .apply(scene)
                                .expect("undoing an edit that was just applied");
                        }
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }

    /// The edit with every file it writes keeping the `//@` header (an asset's id, tags and
    /// reference ids, Phase 73a) the file had before it, where the new text has none: the
    /// editor's forms write a whole RON file from their own fields and know nothing of the
    /// header, and an asset should not lose its identity to a save.
    pub fn keeping_headers(self) -> Self {
        match self {
            Self::File {
                path,
                before,
                after: Some(text),
            } if ackee_engine::assetdb::meta::keeps_header(&path.to_string_lossy()) => {
                let after = ackee_engine::assetdb::keep_header(before.as_deref(), &text);
                Self::File {
                    path,
                    before,
                    after: Some(after),
                }
            }
            Self::Batch(edits) => {
                Self::Batch(edits.into_iter().map(Self::keeping_headers).collect())
            }
            other => other,
        }
    }

    /// Whether the edit changes nothing.
    pub fn is_noop(&self) -> bool {
        match self {
            Self::Entity { before, after, .. } => before == after,
            Self::Move { from, to } => from == to,
            Self::Rename { from, to } => from == to,
            Self::Environment { before, after } => before == after,
            Self::Globals { before, after } => before == after,
            Self::Rules { before, after } => before == after,
            Self::RulesFile { before, after } => before == after,
            Self::Resources { before, after } => before == after,
            Self::File { before, after, .. } => before == after,
            Self::Graph { before, after, .. } => before == after,
            Self::Recipe { before, after, .. } => before == after,
            Self::TerrainPatch { before, after, .. } => before == after,
            Self::TerrainStack { before, after, .. } => before == after,
            Self::Insert { .. } | Self::Remove { .. } | Self::Import { .. } => false,
            Self::Batch(edits) => edits.iter().all(Self::is_noop),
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
        {
            let merged = match (&mut top.edit, &edit) {
                (
                    Edit::Entity {
                        path: top_path,
                        after: top_after,
                        ..
                    },
                    Edit::Entity { path, after, .. },
                ) if top_path == path => {
                    *top_after = after.clone();
                    true
                }
                (
                    Edit::Graph {
                        path: top_path,
                        after: top_after,
                        ..
                    },
                    Edit::Graph { path, after, .. },
                ) if top_path == path => {
                    top_after.clone_from(after);
                    true
                }
                (
                    Edit::Recipe {
                        path: top_path,
                        after: top_after,
                        ..
                    },
                    Edit::Recipe { path, after, .. },
                ) if top_path == path => {
                    top_after.clone_from(after);
                    true
                }
                (
                    Edit::File {
                        path: top_path,
                        after: top_after,
                        ..
                    },
                    Edit::File { path, after, .. },
                ) if top_path == path => {
                    top_after.clone_from(after);
                    true
                }
                // Several entities moved together (one gizmo drag over a multiple
                // selection): the same entities in the same order.
                (Edit::Batch(top_edits), Edit::Batch(edits))
                    if top_edits.len() == edits.len()
                        && top_edits.iter().zip(edits).all(|pair| {
                            matches!(
                                pair,
                                (Edit::Entity { path: a, .. }, Edit::Entity { path: b, .. })
                                    if a == b
                            )
                        }) =>
                {
                    for (top, edit) in top_edits.iter_mut().zip(edits) {
                        if let (
                            Edit::Entity {
                                after: top_after, ..
                            },
                            Edit::Entity { after, .. },
                        ) = (top, edit)
                        {
                            top_after.clone_from(after);
                        }
                    }
                    true
                }
                _ => false,
            };
            if merged {
                top.id = id;
                return;
            }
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

    /// Joins the last `count` undo steps into one called `label` (for an operation made of
    /// smaller ones). Does nothing unless there are that many.
    pub fn combine_last(&mut self, count: usize, label: impl Into<String>) {
        if count < 2 || self.undo.len() < count {
            return;
        }
        let entries = self.undo.split_off(self.undo.len() - count);
        let id = entries.last().map_or(self.next_id, |e| e.id);
        let edits = entries.into_iter().map(|e| e.edit).collect();
        self.undo.push(Entry {
            edit: Edit::Batch(edits),
            label: label.into(),
            merge_key: None,
            id,
        });
    }

    /// Renames the last undo step if it has the label `from`. Returns whether it did.
    pub fn relabel_last_if(&mut self, from: &str, to: impl Into<String>) -> bool {
        match self.undo.last_mut() {
            Some(top) if top.label == from => {
                top.label = to.into();
                true
            }
            _ => false,
        }
    }

    /// Renames the last undo step (for an operation built from a smaller one).
    pub fn relabel_last(&mut self, label: impl Into<String>) {
        if let Some(top) = self.undo.last_mut() {
            top.label = label.into();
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

    /// The undo stack, oldest first: each step's id and label.
    pub fn undo_steps(&self) -> impl DoubleEndedIterator<Item = (u64, &str)> {
        self.undo.iter().map(|e| (e.id, e.label.as_str()))
    }

    /// The redo stack, the next edit to redo first: each step's id and label.
    pub fn redo_steps(&self) -> impl DoubleEndedIterator<Item = (u64, &str)> {
        self.redo.iter().rev().map(|e| (e.id, e.label.as_str()))
    }

    /// The id the next recorded edit gets. Ids only grow, so the edits recorded between two
    /// reads of this are the ones whose ids fall between them.
    pub fn next_id(&self) -> u64 {
        self.next_id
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

    fn parent(name: &str, children: Vec<EntityDesc>) -> EntityDesc {
        EntityDesc {
            children,
            ..named(name)
        }
    }

    fn names(scene: &SceneFile) -> Vec<&str> {
        scene
            .entities
            .iter()
            .map(|e| e.name.as_deref().unwrap_or("?"))
            .collect()
    }

    /// The scene as `name(child child)` text, for compact assertions.
    fn outline(scene: &SceneFile) -> String {
        fn write(entities: &[EntityDesc], out: &mut Vec<String>) {
            for e in entities {
                let mut text = e.name.clone().unwrap_or_default();
                if !e.children.is_empty() {
                    let mut inner = Vec::new();
                    write(&e.children, &mut inner);
                    text = format!("{text}({})", inner.join(" "));
                }
                out.push(text);
            }
        }
        let mut out = Vec::new();
        write(&scene.entities, &mut out);
        out.join(" ")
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
                path: vec![1],
                before: named("b"),
                after: named("B"),
            },
            Edit::Insert {
                path: vec![3],
                entity: named("d"),
            },
            Edit::Remove {
                path: vec![0],
                entity: named("a"),
            },
            Edit::Move {
                from: vec![0],
                to: vec![2],
            },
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
            path: vec![9],
            entity: named("x"),
        };
        assert!(bad.apply(&mut scene).is_err());
        assert_eq!(scene, original, "failed edits change nothing");
    }

    #[test]
    fn nested_edits_moves_and_batches() {
        let mut scene = SceneFile {
            entities: vec![
                parent("a", vec![named("a1"), named("a2")]),
                named("b"),
                parent("c", vec![parent("c1", vec![named("c11")])]),
            ],
            ..Default::default()
        };
        let original = scene.clone();
        assert_eq!(outline(&scene), "a(a1 a2) b c(c1(c11))");
        assert_eq!(
            entity_at(&scene, &[2, 0, 0]).unwrap().name.as_deref(),
            Some("c11")
        );

        // Reparent `b` under `a2`: after removing b, a2 is still at [0, 1].
        let into_a2 = Edit::Move {
            from: vec![1],
            to: vec![0, 1, 0],
        };
        into_a2.apply(&mut scene).unwrap();
        assert_eq!(outline(&scene), "a(a1 a2(b)) c(c1(c11))");
        // Move `a` (which is before `c`) to the end of c1's children.
        let from = vec![0];
        let target = path_after_removal(&[1, 0], &from).unwrap();
        assert_eq!(target, [0, 0]);
        let a_into_c1 = Edit::Move {
            from,
            to: [target, vec![1]].concat(),
        };
        a_into_c1.apply(&mut scene).unwrap();
        assert_eq!(outline(&scene), "c(c1(c11 a(a1 a2(b))))");

        a_into_c1.inverse().apply(&mut scene).unwrap();
        into_a2.inverse().apply(&mut scene).unwrap();
        assert_eq!(scene, original);

        assert!(
            Edit::Move {
                from: vec![0],
                to: vec![0, 1]
            }
            .apply(&mut scene)
            .is_err(),
            "b has no children to insert between"
        );
        assert_eq!(scene, original, "a failed move puts the entity back");
        assert!(path_after_removal(&[0, 1], &[0]).is_none());

        // A failing batch rolls back what it already applied.
        let batch = Edit::Batch(vec![
            Edit::Remove {
                path: vec![1],
                entity: named("b"),
            },
            Edit::Remove {
                path: vec![7],
                entity: named("x"),
            },
        ]);
        assert!(batch.apply(&mut scene).is_err());
        assert_eq!(scene, original);

        let batch = Edit::Batch(vec![
            Edit::Remove {
                path: vec![0, 1],
                entity: named("a2"),
            },
            Edit::Insert {
                path: vec![1, 0],
                entity: named("b0"),
            },
        ]);
        batch.apply(&mut scene).unwrap();
        assert_eq!(outline(&scene), "a(a1) b(b0) c(c1(c11))");
        batch.inverse().apply(&mut scene).unwrap();
        assert_eq!(scene, original);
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
                    path: vec![0],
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
                path: vec![0],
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
                path: vec![1],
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
            history.push(
                Edit::Move {
                    from: vec![i],
                    to: vec![i + 1],
                },
                format!("move {i}"),
                None,
            );
        }
        assert_eq!(
            history.undo_labels().collect::<Vec<_>>(),
            ["move 7", "move 8", "move 9"]
        );
        assert!(
            Edit::Move {
                from: vec![1],
                to: vec![1]
            }
            .is_noop()
        );
    }
}
