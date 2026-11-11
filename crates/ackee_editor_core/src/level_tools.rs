//! Level-editing tools beyond creating, duplicating and deleting: the entity clipboard,
//! selecting by rule (everything, the inverse, children, entities like the selected one) or
//! by a rectangle in the scene view, hiding and locking entities in the scene view, dropping
//! entities onto what is below them, and moving several entities as one.
//!
//! Hidden and locked are the editor's, not the scene's: the game never sees them. They are
//! kept per scene in the project's user file (`.ackee/user.ron`), by scene id, so they last
//! across sessions without showing up in the scene file or its diffs.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use ackee_engine::core::math::{Mat4, Vec2, Vec3};
use ackee_engine::ecs::Entity;
use ackee_engine::reflect::PropertyValue;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::EntityDesc;
use serde::{Deserialize, Serialize};

use crate::editor::{Editor, EntityKind, transform_desc};
use crate::history::{self, Edit};
use crate::picking::{Aabb, Ray};

/// The first line of entities on the clipboard, so pasting text that is not entities says
/// so instead of failing to parse it.
pub const CLIPBOARD_HEADER: &str = "// Ackee entities";

/// Entities on the clipboard: top-level descriptions with their children, positioned in
/// world space.
#[derive(Debug, Serialize, Deserialize)]
struct Clipboard {
    entities: Vec<EntityDesc>,
}

/// What "Select Matching" compares with the primary selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Matching {
    /// The same kind of entity: lights, cameras, meshes, ...
    Kind,
    /// Instances of the same prefab.
    Prefab,
    /// The same mesh.
    Mesh,
    /// The same material.
    Material,
}

impl Matching {
    pub const ALL: [Self; 4] = [Self::Kind, Self::Prefab, Self::Mesh, Self::Material];

    pub fn label(self) -> &'static str {
        match self {
            Self::Kind => "Same Kind",
            Self::Prefab => "Same Prefab",
            Self::Mesh => "Same Mesh",
            Self::Material => "Same Material",
        }
    }
}

/// The editor's view of one scene that the scene file doesn't hold: what is hidden and what
/// is locked, by scene id, and the camera bookmarks.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneViewState {
    pub hidden: BTreeSet<u64>,
    pub locked: BTreeSet<u64>,
    /// Saved views, by the number key that recalls them (1 to 9).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub bookmarks: BTreeMap<u8, CameraBookmark>,
}

impl SceneViewState {
    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty() && self.locked.is_empty() && self.bookmarks.is_empty()
    }
}

/// A saved scene view.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CameraBookmark {
    pub focus: [f32; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    #[serde(default)]
    pub orthographic: bool,
}

impl Editor {
    // ----- Clipboard ---------------------------------------------------------------------

    /// The selected entities (with their children) as clipboard text, or `None` when nothing
    /// that the scene authors is selected. Children are copied where they are in the world,
    /// since they paste at the top level.
    pub fn copy_selection(&self) -> Result<Option<String>, String> {
        self.require_editing()?;
        let authored: Vec<Entity> = self
            .selected()
            .into_iter()
            .filter(|&e| self.path_of(e).is_some())
            .collect();
        let paths = self.topmost_paths(&authored)?;
        if paths.is_empty() {
            return Ok(None);
        }
        let mut entities = Vec::with_capacity(paths.len());
        for path in &paths {
            let mut desc = history::entity_at(self.document(), path)
                .expect("the document has the entity")
                .clone();
            if path.len() > 1
                && let Some(world) = self
                    .entity_at_path(path)
                    .and_then(|e| self.world_transform(e))
            {
                desc.transform = transform_desc(&desc.transform, &world);
            }
            entities.push(desc);
        }
        let text = ron::ser::to_string_pretty(
            &Clipboard { entities },
            ron::ser::PrettyConfig::default().struct_names(true),
        )
        .map_err(|e| e.to_string())?;
        Ok(Some(format!("{CLIPBOARD_HEADER}\n{text}\n")))
    }

    /// Copies the selection and deletes it, as one undo step.
    pub fn cut_selection(&mut self) -> Result<Option<String>, String> {
        let Some(text) = self.copy_selection()? else {
            return Ok(None);
        };
        let selected = self.selected();
        self.delete_all(&selected, "Cut")?;
        Ok(Some(text))
    }

    /// Whether `text` looks like entities copied from the editor.
    pub fn is_entity_clipboard(text: &str) -> bool {
        text.trim_start().starts_with(CLIPBOARD_HEADER)
    }

    /// Adds the entities on the clipboard to the end of the scene as one undo step and
    /// selects them. With `at`, they are moved so their middle is there ("Paste Here");
    /// otherwise they land where they were copied from.
    pub fn paste(&mut self, text: &str, at: Option<Vec3>) -> Result<Vec<Entity>, String> {
        self.require_editing()?;
        let body = text
            .trim_start()
            .strip_prefix(CLIPBOARD_HEADER)
            .ok_or("the clipboard holds no entities")?;
        let clipboard: Clipboard = ron::from_str(body)
            .map_err(|e| format!("the entities on the clipboard can't be read: {e}"))?;
        if clipboard.entities.is_empty() {
            return Ok(Vec::new());
        }
        let offset = at.map_or(Vec3::ZERO, |at| {
            let sum: Vec3 = clipboard
                .entities
                .iter()
                .map(|e| Vec3::from_array(e.transform.translation))
                .sum();
            at - sum / clipboard.entities.len() as f32
        });
        let mut steps = Vec::new();
        let mut pasted = Vec::new();
        for mut desc in clipboard.entities {
            let base = desc.name.clone().unwrap_or_else(|| "Entity".into());
            desc.name = Some(self.unique_name(&base));
            self.give_fresh_ids(&mut desc);
            let translation = Vec3::from_array(desc.transform.translation) + offset;
            desc.transform.translation = translation.to_array();
            let path = vec![self.document().entities.len()];
            self.apply_step(
                &mut steps,
                Edit::Insert {
                    path: path.clone(),
                    entity: desc,
                },
            )?;
            pasted.push(path);
        }
        self.commit(steps, "Paste");
        let pasted: Vec<Entity> = pasted
            .iter()
            .filter_map(|p| self.entity_at_path(p))
            .collect();
        self.set_selection(pasted.clone());
        Ok(pasted)
    }

    // ----- Selecting by rule -------------------------------------------------------------

    /// The entities selection rules choose from: in edit mode the ones the scene authors
    /// (not those a prefab adds to an instance), in play mode every one; hidden ones never.
    fn selectable(&self) -> Vec<(Entity, EntityKind)> {
        let editing = self.is_editing();
        self.hierarchy()
            .into_iter()
            .filter(|row| !editing || row.path.is_some())
            .filter(|row| !self.is_hidden(row.entity))
            .map(|row| (row.entity, row.kind))
            .collect()
    }

    /// Selects every entity that isn't hidden.
    pub fn select_all(&mut self) {
        let all = self.selectable().into_iter().map(|(e, _)| e).collect();
        self.set_selection(all);
    }

    /// Selects what wasn't selected, and nothing that was.
    pub fn invert_selection(&mut self) {
        let inverted = self
            .selectable()
            .into_iter()
            .map(|(e, _)| e)
            .filter(|&e| !self.is_selected(e))
            .collect();
        self.set_selection(inverted);
    }

    /// Replaces the selection with the selected entities' children, or with all their
    /// descendants.
    pub fn select_children(&mut self, descendants: bool) {
        let mut chosen = Vec::new();
        let mut stack: Vec<Entity> = self.selected().into_iter().rev().collect();
        while let Some(entity) = stack.pop() {
            for child in self.children_of(entity).into_iter().rev() {
                if !chosen.contains(&child) && !self.is_hidden(child) {
                    chosen.push(child);
                    if descendants {
                        stack.push(child);
                    }
                }
            }
        }
        if !chosen.is_empty() {
            self.set_selection(chosen);
        }
    }

    /// Selects the parents of the selected entities (top-level entities stay selected).
    pub fn select_parents(&mut self) {
        let parents = self
            .selected()
            .into_iter()
            .map(|e| self.parent_of(e).unwrap_or(e))
            .collect();
        self.set_selection(parents);
    }

    /// Selects every entity that matches the primary selection by `rule`, keeping the
    /// primary one primary. Does nothing without a selection or when the primary selection
    /// has nothing to match by (no prefab, no mesh, no material).
    pub fn select_matching(&mut self, rule: Matching) {
        let Some(primary) = self.selection() else {
            return;
        };
        let key = |editor: &Self, entity: Entity, kind: EntityKind| -> Option<String> {
            let desc = editor.description(entity)?;
            match rule {
                Matching::Kind => Some(format!("{kind:?}")),
                Matching::Prefab => editor.instance(entity).and_then(|i| i.prefab.clone()),
                Matching::Mesh => desc.mesh.map(|m| format!("{m:?}")),
                Matching::Material => desc.material.map(|m| format!("{m:?}")),
            }
        };
        let rows = self.selectable();
        let Some(wanted) = rows
            .iter()
            .find(|(e, _)| *e == primary)
            .and_then(|&(e, kind)| key(self, e, kind))
        else {
            return;
        };
        let mut matching: Vec<Entity> = rows
            .iter()
            .filter(|&&(e, kind)| e != primary && key(self, e, kind).as_ref() == Some(&wanted))
            .map(|&(e, _)| e)
            .collect();
        matching.push(primary);
        self.set_selection(matching);
    }

    /// The entities whose middle is inside a rectangle of the scene view, given in the
    /// view's normalized coordinates (0,0 top-left to 1,1 bottom-right) from one corner to
    /// the other. Hidden and locked entities are left out, as they are from clicking.
    pub fn entities_in_rect(&mut self, aspect: f32, corner: Vec2, other: Vec2) -> Vec<Entity> {
        let (min, max) = (corner.min(other), corner.max(other));
        let camera = self.camera;
        let rows = self.selectable();
        let mut inside = Vec::new();
        for (entity, _) in rows {
            if self.is_locked(entity) {
                continue;
            }
            let shapes = self.shapes(entity);
            let middle = crate::picking::bounding_sphere(&shapes)
                .map(|(center, _)| center)
                .or_else(|| self.world_transform(entity).map(|t| t.translation));
            if let Some(uv) = middle.and_then(|p| camera.project(p, aspect))
                && uv.cmpge(min).all()
                && uv.cmple(max).all()
            {
                inside.push(entity);
            }
        }
        inside
    }

    /// Where a ray from the scene view first meets the scene: an entity that isn't hidden, a
    /// terrain, or else the ground plane (Y = 0) when it is within 500 m, or else a point
    /// 10 m along the ray. For placing things where the cursor points.
    pub fn point_under(&mut self, ray: &Ray) -> Vec3 {
        let rows: Vec<Entity> = self
            .hierarchy()
            .into_iter()
            .map(|row| row.entity)
            .filter(|&e| !self.is_hidden(e))
            .filter(|&e| self.description(e).is_none_or(|d| d.terrain.is_none()))
            .collect();
        let candidates: Vec<_> = rows.into_iter().map(|e| (e, self.shapes(e))).collect();
        let on_entity = crate::picking::pick(ray, candidates).map(|(_, distance)| distance);
        let on_terrain = self
            .terrain_hit(ray)
            .map(|(_, point)| point.distance(ray.origin));
        let nearest = match (on_entity, on_terrain) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match nearest {
            Some(distance) => ray.origin + ray.direction * distance,
            None => ray
                .intersect_plane_y(0.0)
                .filter(|p| p.distance(ray.origin) < 500.0)
                .unwrap_or(ray.origin + ray.direction * 10.0),
        }
    }

    // ----- Hiding and locking ------------------------------------------------------------

    /// Whether the entity or one of its parents is hidden in the scene view.
    pub fn is_hidden(&self, entity: Entity) -> bool {
        self.flagged(entity, |state, id| state.hidden.contains(&id))
    }

    /// Whether the entity itself (not a parent) is hidden.
    pub fn is_hidden_itself(&self, entity: Entity) -> bool {
        self.scene_id(entity)
            .is_some_and(|id| self.view_state.hidden.contains(&id))
    }

    /// Whether the entity or one of its parents is locked: the scene view won't pick it and
    /// the gizmo won't move it.
    pub fn is_locked(&self, entity: Entity) -> bool {
        self.flagged(entity, |state, id| state.locked.contains(&id))
    }

    /// Whether the entity itself (not a parent) is locked.
    pub fn is_locked_itself(&self, entity: Entity) -> bool {
        self.scene_id(entity)
            .is_some_and(|id| self.view_state.locked.contains(&id))
    }

    fn flagged(&self, entity: Entity, test: impl Fn(&SceneViewState, u64) -> bool) -> bool {
        if self.view_state.is_empty() {
            return false;
        }
        let mut current = Some(entity);
        while let Some(entity) = current {
            if self
                .scene_id(entity)
                .is_some_and(|id| test(&self.view_state, id))
            {
                return true;
            }
            current = self.parent_of(entity);
        }
        false
    }

    /// Hides or shows entities (and so their children) in the scene view. Hidden entities
    /// leave the selection.
    pub fn set_hidden(&mut self, entities: &[Entity], hidden: bool) {
        for &entity in entities {
            if let Some(id) = self.scene_id(entity) {
                if hidden {
                    self.view_state.hidden.insert(id);
                } else {
                    self.view_state.hidden.remove(&id);
                }
            }
        }
        if hidden {
            let selection: Vec<Entity> = self
                .selected()
                .into_iter()
                .filter(|&e| !self.is_hidden(e))
                .collect();
            self.set_selection(selection);
        }
        self.save_view_state();
    }

    /// Hides the selected entities.
    pub fn hide_selection(&mut self) {
        let selected = self.selected();
        self.set_hidden(&selected, true);
    }

    /// Shows every hidden entity.
    pub fn show_all(&mut self) {
        if self.view_state.hidden.is_empty() {
            return;
        }
        self.view_state.hidden.clear();
        self.save_view_state();
    }

    /// Hides everything but the selection: its entities, their children and the parents
    /// they need to be seen.
    pub fn isolate_selection(&mut self) {
        let selected = self.selected();
        if selected.is_empty() {
            return;
        }
        let mut keep: HashSet<Entity> = HashSet::new();
        for &entity in &selected {
            let mut current = Some(entity);
            while let Some(e) = current {
                keep.insert(e);
                current = self.parent_of(e);
            }
        }
        let under_selection = |editor: &Self, entity: Entity| {
            let mut current = editor.parent_of(entity);
            while let Some(e) = current {
                if selected.contains(&e) {
                    return true;
                }
                current = editor.parent_of(e);
            }
            false
        };
        let hide: Vec<Entity> = self
            .hierarchy()
            .into_iter()
            .map(|row| row.entity)
            .filter(|&e| !keep.contains(&e) && !under_selection(self, e))
            .filter(|&e| self.parent_of(e).is_none_or(|p| keep.contains(&p)))
            .collect();
        self.view_state.hidden.clear();
        self.set_hidden(&hide, true);
    }

    /// Every entity the scene view doesn't draw: the hidden ones and their children.
    pub fn hidden_entities(&self) -> HashSet<Entity> {
        if self.view_state.hidden.is_empty() {
            return HashSet::new();
        }
        self.hierarchy()
            .into_iter()
            .map(|row| row.entity)
            .filter(|&e| self.is_hidden(e))
            .collect()
    }

    /// How many entities are hidden themselves (not counting their children).
    pub fn hidden_count(&self) -> usize {
        self.view_state.hidden.len()
    }

    /// Locks or unlocks entities (and so their children).
    pub fn set_locked(&mut self, entities: &[Entity], locked: bool) {
        for &entity in entities {
            if let Some(id) = self.scene_id(entity) {
                if locked {
                    self.view_state.locked.insert(id);
                } else {
                    self.view_state.locked.remove(&id);
                }
            }
        }
        self.save_view_state();
    }

    /// Locks the selection, or unlocks it when its primary entity is locked.
    pub fn toggle_lock_selection(&mut self) {
        let Some(primary) = self.selection() else {
            return;
        };
        let lock = !self.is_locked_itself(primary);
        let selected = self.selected();
        self.set_locked(&selected, lock);
    }

    /// Unlocks every locked entity.
    pub fn unlock_all(&mut self) {
        if self.view_state.locked.is_empty() {
            return;
        }
        self.view_state.locked.clear();
        self.save_view_state();
    }

    /// The key the open scene's view state is kept under in the user file: its path from the
    /// project directory, with forward slashes (`../assets/level.ron` for a scene beside it).
    fn view_state_key(&self) -> Option<(std::path::PathBuf, String)> {
        let project = self.project()?;
        let scene = self.scene_path()?;
        let from: Vec<_> = project.dir.components().collect();
        let to: Vec<_> = scene.components().collect();
        let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
        if common == 0 {
            return None;
        }
        let mut parts: Vec<String> = vec!["..".into(); from.len() - common];
        parts.extend(
            to[common..]
                .iter()
                .map(|c| c.as_os_str().to_string_lossy().into_owned()),
        );
        Some((project.dir.clone(), parts.join("/")))
    }

    /// Reads the open scene's hidden and locked entities from the user file.
    pub(crate) fn load_view_state(&mut self) {
        self.view_state = self
            .view_state_key()
            .and_then(|(dir, key)| crate::graph_debug::UserFile::load(&dir).scenes.remove(&key))
            .unwrap_or_default();
    }

    pub(crate) fn save_view_state(&self) {
        let Some((dir, key)) = self.view_state_key() else {
            return;
        };
        let mut file = crate::graph_debug::UserFile::load(&dir);
        if self.view_state.is_empty() {
            if file.scenes.remove(&key).is_none() {
                return;
            }
        } else {
            file.scenes.insert(key, self.view_state.clone());
        }
        if let Err(error) = file.save(&dir) {
            ackee_engine::core::log::error!(%error, "cannot save hidden and locked entities");
        }
    }

    /// The world-space bounds of the selection's movable entities and their children.
    pub fn selection_bounds(&mut self) -> Option<Aabb> {
        let mut shapes = Vec::new();
        let mut stack = self.movable_selection();
        while let Some(e) = stack.pop() {
            shapes.extend(self.shapes(e));
            stack.extend(self.children_of(e));
        }
        Aabb::from_points(
            shapes
                .iter()
                .flat_map(|(b, m)| b.corners().map(|c| m.transform_point3(c))),
        )
    }

    // ----- Groups ---------------------------------------------------------------------------

    /// Puts the selected entities under a new empty entity, "Group", placed at the middle of
    /// the bottom of their bounds (where it is handy to move them from), keeping where they are
    /// in the world, and selects it. The group goes last among the first member's siblings.
    /// One undo step.
    pub fn group_selection(&mut self) -> Result<Option<Entity>, String> {
        self.require_editing()?;
        let authored: Vec<Entity> = self
            .selected()
            .into_iter()
            .filter(|&e| self.path_of(e).is_some())
            .collect();
        let paths = self.topmost_paths(&authored)?;
        if paths.is_empty() {
            return Ok(None);
        }
        let members: Vec<Entity> = paths
            .iter()
            .filter_map(|p| self.entity_at_path(p))
            .collect();
        let mut shapes = Vec::new();
        for &member in &members {
            let mut stack = vec![member];
            while let Some(e) = stack.pop() {
                shapes.extend(self.shapes(e));
                stack.extend(self.children_of(e));
            }
        }
        let corners = shapes
            .iter()
            .flat_map(|(b, m)| b.corners().map(|c| m.transform_point3(c)));
        let pivot = Aabb::from_points(corners)
            .map(|b| Vec3::new(b.center().x, b.min.y, b.center().z))
            .or_else(|| self.world_transform(members[0]).map(|t| t.translation))
            .unwrap_or(Vec3::ZERO);
        // The group sits where the first member does in the tree.
        let first = members[0];
        let parent = self.parent_of(first);
        let parent_world = parent
            .and_then(|p| self.world_transform(p))
            .unwrap_or_default();
        let local = parent_world.relative(&Transform::from_translation(pivot));
        let steps_before = self.history.undo_steps().count();
        let group_desc = EntityDesc {
            name: Some("Group".into()),
            transform: transform_desc(&Default::default(), &local),
            ..Default::default()
        };
        let group = self.create_in(parent, group_desc, "Group")?;
        let group_id = self.saved_scene_id(group);
        let result = self.reparent(&members, crate::editor::DropTarget::Into(Some(group)));
        let made = self.history.undo_steps().count() - steps_before;
        if let Err(error) = result {
            for _ in 0..made {
                let _ = self.undo();
            }
            return Err(error);
        }
        self.history.combine_last(made, "Group");
        // Reparenting can respawn entities: find the group again by its id.
        let group = group_id
            .and_then(|id| self.entity_with_scene_id(id))
            .unwrap_or(group);
        self.select(Some(group));
        Ok(Some(group))
    }

    /// Takes the children out of each selected entity that has any (a group) and puts them
    /// beside it, keeping where they are in the world, then deletes the emptied entity if
    /// it has no components of its own. Selects what was in the groups. One undo step.
    pub fn ungroup_selection(&mut self) -> Result<Vec<Entity>, String> {
        self.require_editing()?;
        let groups: Vec<Entity> = self
            .selected()
            .into_iter()
            .filter(|&e| self.path_of(e).is_some() && !self.children_of(e).is_empty())
            .collect();
        if groups.is_empty() {
            return Ok(Vec::new());
        }
        let steps_before = self.history.undo_steps().count();
        let mut freed_paths = Vec::new();
        for group in groups {
            // Entities move around as their siblings do: find the group again by its id.
            let Some(id) = self.saved_scene_id(group) else {
                continue;
            };
            let Some(group) = self.entity_with_scene_id(id) else {
                continue;
            };
            let children = self.children_of(group);
            let ids: Vec<u64> = children
                .iter()
                .filter_map(|&c| self.saved_scene_id(c))
                .collect();
            if let Err(error) = self.reparent(&children, crate::editor::DropTarget::After(group)) {
                let made = self.history.undo_steps().count() - steps_before;
                for _ in 0..made {
                    let _ = self.undo();
                }
                return Err(error);
            }
            freed_paths.extend(ids);
            let Some(group) = self.entity_with_scene_id(id) else {
                continue;
            };
            let empty = self.description(group).is_some_and(|d| {
                let bare = EntityDesc {
                    name: d.name.clone(),
                    id: d.id,
                    transform: d.transform,
                    ..Default::default()
                };
                bare == d
            });
            if empty {
                self.delete(group)?;
            }
        }
        let made = self.history.undo_steps().count() - steps_before;
        self.history.combine_last(made, "Ungroup");
        let freed: Vec<Entity> = freed_paths
            .into_iter()
            .filter_map(|id| self.entity_with_scene_id(id))
            .collect();
        self.set_selection(freed.clone());
        Ok(freed)
    }

    // ----- Camera bookmarks and piloting -------------------------------------------------

    /// Saves the scene view under a number key (1 to 9).
    pub fn set_bookmark(&mut self, slot: u8) {
        let camera = self.camera;
        self.view_state.bookmarks.insert(
            slot,
            CameraBookmark {
                focus: camera.focus.to_array(),
                yaw: camera.yaw,
                pitch: camera.pitch,
                distance: camera.distance,
                orthographic: camera.orthographic,
            },
        );
        self.save_view_state();
    }

    /// Goes to the view saved under a number key. Returns whether there was one.
    pub fn recall_bookmark(&mut self, slot: u8) -> bool {
        let Some(bookmark) = self.view_state.bookmarks.get(&slot).copied() else {
            return false;
        };
        self.camera.focus = Vec3::from_array(bookmark.focus);
        self.camera.yaw = bookmark.yaw;
        self.camera.pitch = bookmark.pitch;
        self.camera.distance = bookmark.distance;
        self.camera.orthographic = bookmark.orthographic;
        true
    }

    /// Forgets a saved view.
    pub fn clear_bookmark(&mut self, slot: u8) {
        if self.view_state.bookmarks.remove(&slot).is_some() {
            self.save_view_state();
        }
    }

    /// The number keys that have a view saved under them.
    pub fn bookmarks(&self) -> Vec<u8> {
        self.view_state.bookmarks.keys().copied().collect()
    }

    /// Puts the scene view where an entity is, looking the way it faces ("Snap View to
    /// Object"; piloting a camera starts here).
    pub fn view_from_entity(&mut self, entity: Entity) -> bool {
        let Some(world) = self.world_transform(entity) else {
            return false;
        };
        self.camera.look_from(&world);
        true
    }

    /// Moves an entity to where the scene view is, facing the way it looks ("Snap Object to
    /// View"; piloting a camera moves it like this every frame, one undo step per drag with a
    /// `merge_key`). Its scale stays.
    pub fn move_entity_to_view(
        &mut self,
        entity: Entity,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let Some(world) = self.world_transform(entity) else {
            return Ok(());
        };
        let view = self.camera.transform();
        let moved = Transform {
            translation: view.translation,
            rotation: view.rotation,
            scale: world.scale,
        };
        if moved.translation.abs_diff_eq(world.translation, 1e-5)
            && moved.rotation.abs_diff_eq(world.rotation, 1e-6)
        {
            return Ok(());
        }
        self.set_world_transform(entity, moved, merge_key)?;
        // A step merged into a pilot drag's keeps that name.
        self.history.relabel_last_if("Transform", "Snap to View");
        Ok(())
    }

    // ----- Editing several entities ------------------------------------------------------

    /// The inspector's edit of several entities at once: `primary` becomes `after` (its
    /// gameplay components aside, which [`Editor::set_property_many`] edits), and every
    /// entity in `others` gets the same fields changed, as one undo step. A field is anything
    /// down to one number of a vector, so moving the X of three entities' positions leaves
    /// their Y and Z alone; a component added or removed is added to or removed from all.
    pub fn modify_many(
        &mut self,
        primary: Entity,
        before: &EntityDesc,
        after: &EntityDesc,
        others: &[Entity],
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let keep_components = |target: &mut EntityDesc, replacement: EntityDesc| {
            let components = std::mem::take(&mut target.components);
            *target = replacement;
            target.components = components;
        };
        let mut edits =
            vec![self.entity_edit(primary, |target| keep_components(target, after.clone()))?];
        let (from, to) = (desc_value(before)?, desc_value(after)?);
        for &other in others {
            if other == primary {
                continue;
            }
            let Some(desc) = self.description(other) else {
                continue;
            };
            // The whole description: the diff leaves what it doesn't hold alone.
            let mut value = serde_json::to_value(&desc).map_err(|e| e.to_string())?;
            carry_changes(&from, &to, &mut value);
            let patched: EntityDesc = serde_json::from_value(value)
                .map_err(|e| format!("cannot apply the change to every selected entity: {e}"))?;
            edits.push(self.entity_edit(other, |target| keep_components(target, patched))?);
        }
        self.perform_batch(edits, label, merge_key)
    }

    /// Sets a gameplay component's property on every entity in `entities` that has the
    /// component, as one undo step (merging with the drag's other steps by `merge_key`).
    pub fn set_property_many(
        &mut self,
        entities: &[Entity],
        component: &str,
        property: &str,
        value: PropertyValue,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        if let [entity] = entities {
            return self.set_property(*entity, component, property, value, merge_key);
        }
        if !self.is_editing() {
            for &entity in entities {
                self.set_property(entity, component, property, value.clone(), None)?;
            }
            return Ok(());
        }
        let literal = self.property_literal(component, property, &value)?;
        let mut edits = Vec::new();
        for &entity in entities {
            let has = self
                .description(entity)
                .is_some_and(|d| d.components.iter().any(|c| c.type_name == component));
            if !has || self.path_of(entity).is_none() {
                continue;
            }
            edits.push(self.entity_edit(entity, |desc| {
                if let Some(c) = desc
                    .components
                    .iter_mut()
                    .find(|c| c.type_name == component)
                {
                    c.properties.insert(property.to_owned(), literal.clone());
                }
            })?);
        }
        self.perform_batch(edits, &format!("Set {property}"), merge_key)
    }

    /// Applies edits as one undo step. Every edit is kept in the step, changed or not, so
    /// the steps of one drag have the same shape and merge by `merge_key`.
    pub(crate) fn perform_batch(
        &mut self,
        edits: Vec<Edit>,
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        self.require_editing()?;
        let mut edits: Vec<Edit> = edits.into_iter().map(Edit::keeping_headers).collect();
        if edits.iter().all(Edit::is_noop) {
            return Ok(());
        }
        if edits.len() == 1 {
            return self.perform(edits.pop().expect("one edit"), label, merge_key);
        }
        let mut applied: Vec<&Edit> = Vec::new();
        for edit in &edits {
            if edit.is_noop() {
                continue;
            }
            if let Err(error) = self.apply_edit(edit) {
                for done in applied.iter().rev() {
                    self.apply_edit(&done.inverse())
                        .expect("undoing an edit that was just applied");
                }
                return Err(error);
            }
            applied.push(edit);
        }
        self.history.push(Edit::Batch(edits), label, merge_key);
        Ok(())
    }

    // ----- Moving several entities -------------------------------------------------------

    /// Moves entities to world-space transforms as one undo step. With a `merge_key`, calls
    /// with the same key and the same entities (one gizmo drag) merge into one step. In play
    /// mode only the running game changes.
    pub fn set_world_transforms(
        &mut self,
        moves: &[(Entity, Transform)],
        label: &str,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        if let [(entity, transform)] = moves {
            return self.set_world_transform(*entity, *transform, merge_key);
        }
        let local = |editor: &Self, entity: Entity, transform: Transform| match editor
            .parent_of(entity)
            .and_then(|parent| editor.world_transform(parent))
        {
            Some(parent) => parent.relative(&transform),
            None => transform,
        };
        if !self.is_editing() {
            for &(entity, transform) in moves {
                let transform = local(self, entity, transform);
                let _ = self.world.insert(entity, transform);
            }
            return Ok(());
        }
        let mut edits = Vec::with_capacity(moves.len());
        for &(entity, transform) in moves {
            let transform = Transform {
                rotation: crate::picking::sanitize_rotation(transform.rotation),
                ..local(self, entity, transform)
            };
            edits.push(self.entity_edit(entity, |desc| {
                desc.transform = transform_desc(&desc.transform, &transform);
            })?);
        }
        self.perform_batch(edits, label, merge_key)
    }

    /// The selected entities a transform tool moves: the topmost authored ones (children
    /// move with their parents) that aren't locked, primary last.
    pub fn movable_selection(&self) -> Vec<Entity> {
        let selected = self.selected();
        let mut movable: Vec<Entity> = selected
            .iter()
            .copied()
            .filter(|&e| !self.is_locked(e))
            .filter(|&e| !self.is_editing() || self.path_of(e).is_some())
            .filter(|&e| {
                let mut current = self.parent_of(e);
                while let Some(parent) = current {
                    if selected.contains(&parent) {
                        return false;
                    }
                    current = self.parent_of(parent);
                }
                true
            })
            .collect();
        if let Some(primary) = self.selection()
            && let Some(at) = movable.iter().position(|&e| e == primary)
        {
            let primary = movable.remove(at);
            movable.push(primary);
        }
        movable
    }

    /// Moves every movable selected entity the way `from` became `to` (the primary
    /// entity's world transform before and after a gizmo drag step): around the primary
    /// entity, as one rigid group.
    pub fn transform_selection(
        &mut self,
        from: &Transform,
        to: &Transform,
        merge_key: Option<String>,
    ) -> Result<(), String> {
        let delta = to.matrix() * from.matrix().inverse();
        let moves: Vec<(Entity, Transform)> = self
            .movable_selection()
            .into_iter()
            .filter_map(|e| {
                let world = self.world_transform(e)?;
                Some((e, transform_from_matrix(delta * world.matrix())))
            })
            .collect();
        self.set_world_transforms(&moves, "Transform", merge_key)
    }

    // ----- Dropping to the floor ---------------------------------------------------------

    /// Moves each movable selected entity straight down until the bottom of its bounds rests
    /// on the first thing below it: another entity's bounds or a terrain. Entities with nothing below them stay put. One undo step;
    /// returns how many entities moved.
    pub fn snap_selection_to_floor(&mut self) -> Result<usize, String> {
        self.require_editing()?;
        let moving = self.movable_selection();
        if moving.is_empty() {
            return Ok(0);
        }
        let mut carried: HashSet<Entity> = HashSet::new();
        let mut stack = moving.clone();
        while let Some(entity) = stack.pop() {
            if carried.insert(entity) {
                stack.extend(self.children_of(entity));
            }
        }
        let rows: Vec<Entity> = self.hierarchy().into_iter().map(|r| r.entity).collect();
        let mut obstacles = Vec::new();
        for entity in rows {
            if carried.contains(&entity) || self.is_hidden(entity) {
                continue;
            }
            // A terrain's box is only a marker; its ground is traced below.
            if self
                .description(entity)
                .is_some_and(|d| d.terrain.is_some())
            {
                continue;
            }
            obstacles.push((entity, self.shapes(entity)));
        }
        let mut moves = Vec::new();
        for entity in moving {
            let mut subtree = vec![entity];
            let mut shapes = Vec::new();
            while let Some(e) = subtree.pop() {
                shapes.extend(self.shapes(e));
                subtree.extend(self.children_of(e));
            }
            let corners = shapes
                .iter()
                .flat_map(|(b, m)| b.corners().map(|c| m.transform_point3(c)));
            let (Some(bounds), Some(world)) =
                (Aabb::from_points(corners), self.world_transform(entity))
            else {
                continue;
            };
            let center = bounds.center();
            let ray = Ray {
                origin: Vec3::new(center.x, bounds.min.y + 1e-3, center.z),
                direction: Vec3::NEG_Y,
            };
            // What the entity is already sunk into (the ray starts inside it) isn't a floor.
            let on_entity = obstacles
                .iter()
                .flat_map(|(_, shapes)| shapes)
                .filter_map(|(bounds, matrix)| ray.intersect_box(bounds, matrix))
                .filter(|&distance| distance > 0.0)
                .min_by(f32::total_cmp)
                .map(|distance| ray.origin.y - distance);
            let on_terrain = self.terrain_hit(&ray).map(|(_, point)| point.y);
            let floor = match (on_entity, on_terrain) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            };
            let Some(floor) = floor else {
                continue;
            };
            let lift = floor - bounds.min.y;
            if lift.abs() > 1e-5 {
                moves.push((
                    entity,
                    Transform {
                        translation: world.translation + Vec3::Y * lift,
                        ..world
                    },
                ));
            }
        }
        let moved = moves.len();
        match moves.as_slice() {
            [] => {}
            [(entity, transform)] => {
                self.set_world_transform(*entity, *transform, None)?;
                self.history.relabel_last("Snap to Floor");
            }
            _ => self.set_world_transforms(&moves, "Snap to Floor", None)?,
        }
        self.history.seal();
        Ok(moved)
    }
}

/// An entity description as a tree of fields, without what belongs to the entity alone
/// (its name, id, prefab, children and gameplay components), which a multiple edit never
/// copies from one entity to another.
fn desc_value(desc: &EntityDesc) -> Result<serde_json::Value, String> {
    let mut value = serde_json::to_value(desc).map_err(|e| e.to_string())?;
    if let Some(fields) = value.as_object_mut() {
        for own in ["name", "id", "prefab", "children", "components"] {
            fields.remove(own);
        }
    }
    Ok(value)
}

/// Makes the same changes to `target` that turned `before` into `after`: fields that differ
/// are recursed into where all three have the same shape (objects with the key, arrays of
/// the same length) and replaced where they don't.
pub(crate) fn carry_changes(
    before: &serde_json::Value,
    after: &serde_json::Value,
    target: &mut serde_json::Value,
) {
    use serde_json::Value;
    if before == after {
        return;
    }
    match (before, after, &mut *target) {
        (Value::Object(b), Value::Object(a), Value::Object(t)) => {
            for (key, after_field) in a {
                let before_field = b.get(key).unwrap_or(&Value::Null);
                if before_field == after_field {
                    continue;
                }
                match t.get_mut(key) {
                    Some(target_field) => carry_changes(before_field, after_field, target_field),
                    None => {
                        t.insert(key.clone(), after_field.clone());
                    }
                }
            }
            for key in b.keys().filter(|k| !a.contains_key(*k)) {
                t.remove(key);
            }
        }
        (Value::Array(b), Value::Array(a), Value::Array(t))
            if b.len() == a.len() && a.len() == t.len() =>
        {
            for ((before_item, after_item), target_item) in b.iter().zip(a).zip(t.iter_mut()) {
                carry_changes(before_item, after_item, target_item);
            }
        }
        _ => *target = after.clone(),
    }
}

/// The translation, rotation and scale of an affine matrix (shear is dropped).
pub fn transform_from_matrix(matrix: Mat4) -> Transform {
    let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
    Transform {
        translation,
        rotation: crate::picking::sanitize_rotation(rotation),
        scale,
    }
}
