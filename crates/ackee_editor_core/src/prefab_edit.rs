//! Working on prefabs themselves (Phase 47a): a prefab opened on its own and edited, an
//! instance's overrides listed and each applied to its prefab or reverted, and variants -- a
//! prefab based on another, with overrides of its own.
//!
//! Everything stays within the per-section, per-component merge scenes already use
//! (`merge_prefab`): an override is a whole engine section or a gameplay component's
//! properties, never a single field of a section. A variant is a prefab file whose root names
//! another prefab, which the scene format already resolves in a chain.

use std::path::{Path, PathBuf};

use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{EntityDesc, SceneFile};
use serde_json::Value;

use crate::editor::Editor;
use crate::history::{self, Edit};

/// One override an instance makes of its prefab.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrefabOverride {
    /// An engine section (`mesh`, `light`, ...) the instance replaces whole.
    Section(String),
    /// A gameplay component, by type, whose properties the instance sets.
    Component(String),
}

/// The prefab being edited on its own, and the scene to go back to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PrefabEdit {
    pub(crate) prefab: PathBuf,
    pub(crate) scene: Option<PathBuf>,
}

/// An entity's fields as JSON: the sections it sets and nothing it leaves out.
fn fields(entity: &EntityDesc) -> serde_json::Map<String, Value> {
    match serde_json::to_value(entity) {
        Ok(Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    }
}

fn from_fields(map: serde_json::Map<String, Value>) -> Result<EntityDesc, String> {
    serde_json::from_value(Value::Object(map)).map_err(|e| e.to_string())
}

/// What an instance or a variant sets that is not a section: its identity and placement, its
/// own children and the prefab it names.
const NOT_SECTIONS: &[&str] = &[
    "id",
    "name",
    "prefab",
    "transform",
    "children",
    "components",
    "level",
];

/// The overrides an authored instance (or a variant's root) makes, sections by name and then
/// components in file order.
pub fn overrides_of(instance: &EntityDesc) -> Vec<PrefabOverride> {
    if instance.prefab.is_none() {
        return Vec::new();
    }
    let mut out: Vec<PrefabOverride> = fields(instance)
        .into_iter()
        .filter(|(key, value)| !NOT_SECTIONS.contains(&key.as_str()) && !value.is_null())
        .map(|(key, _)| PrefabOverride::Section(key))
        .collect();
    out.sort();
    out.extend(
        instance
            .components
            .iter()
            .map(|c| PrefabOverride::Component(c.type_name.clone())),
    );
    out
}

/// `instance` without `item`: the prefab's shows through again.
pub fn without(instance: &EntityDesc, item: &PrefabOverride) -> Result<EntityDesc, String> {
    match item {
        PrefabOverride::Section(name) => {
            let mut map = fields(instance);
            map.remove(name)
                .ok_or_else(|| format!("the instance does not override `{name}`"))?;
            from_fields(map)
        }
        PrefabOverride::Component(type_name) => {
            let mut out = instance.clone();
            let before = out.components.len();
            out.components.retain(|c| &c.type_name != type_name);
            if out.components.len() == before {
                return Err(format!("the instance does not override `{type_name}`"));
            }
            Ok(out)
        }
    }
}

/// `prefab` with `instance`'s `item` written into it: a section replaced whole, a component's
/// properties set over the prefab's (and the component added, if the prefab lacks it).
pub fn with(
    prefab: &EntityDesc,
    instance: &EntityDesc,
    item: &PrefabOverride,
) -> Result<EntityDesc, String> {
    match item {
        PrefabOverride::Section(name) => {
            let value = fields(instance)
                .remove(name)
                .ok_or_else(|| format!("the instance does not override `{name}`"))?;
            let mut map = fields(prefab);
            map.insert(name.clone(), value);
            from_fields(map)
        }
        PrefabOverride::Component(type_name) => {
            let theirs = instance
                .components
                .iter()
                .find(|c| &c.type_name == type_name)
                .ok_or_else(|| format!("the instance does not override `{type_name}`"))?;
            let mut out = prefab.clone();
            match out
                .components
                .iter_mut()
                .find(|c| &c.type_name == type_name)
            {
                Some(ours) => ours.properties.extend(theirs.properties.clone()),
                None => out.components.push(theirs.clone()),
            }
            Ok(out)
        }
    }
}

impl Editor {
    /// The prefab open on its own, if one is.
    pub fn editing_prefab(&self) -> Option<&Path> {
        self.prefab_edit.as_ref().map(|e| e.prefab.as_path())
    }

    /// Opens a prefab file (under the asset directory) on its own: the document is its one
    /// entity, as authored -- a variant shows as an instance of the prefab it is based on, with
    /// its overrides -- and saving writes the prefab file. The scene open now is opened again
    /// by [`Editor::close_prefab`].
    pub fn open_prefab(&mut self, path: &Path) -> Result<(), String> {
        let path =
            ackee_project::normalize(path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        ackee_project::relative_to(&path, self.asset_root())
            .ok_or_else(|| format!("`{}` is outside the asset directory", path.display()))?;
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("`{}`: {e}", path.display()))?;
        let entity: EntityDesc =
            ron::from_str(&text).map_err(|e| format!("`{}`: {e}", path.display()))?;
        let scene = match &self.prefab_edit {
            Some(edit) => edit.scene.clone(),
            None => self.scene_path().map(Path::to_path_buf),
        };
        self.stop();
        self.prefab_edit = Some(PrefabEdit {
            prefab: path.clone(),
            scene,
        });
        self.path = None;
        self.sub_level_files.clear();
        self.active_level = 0;
        self.document = SceneFile {
            entities: vec![entity],
            ..Default::default()
        };
        self.after_document_replaced();
        Ok(())
    }

    /// Writes the prefab being edited.
    pub(crate) fn save_prefab(&mut self) -> Result<PathBuf, String> {
        let edit = self.prefab_edit.clone().ok_or("no prefab is open")?;
        let mut entity = self
            .document
            .entities
            .first()
            .cloned()
            .ok_or("the prefab has no entity")?;
        // Ids belong to a scene's instances, never to a template (see `prefab_from`).
        entity.visit_mut(&mut |e| e.id = None);
        std::fs::write(&edit.prefab, crate::prefab::to_ron(&entity)?)
            .map_err(|e| format!("`{}`: {e}", edit.prefab.display()))?;
        self.saved_state = self.history.state_id();
        Ok(edit.prefab)
    }

    /// Leaves the prefab and opens again the scene that was open (or a new one).
    pub fn close_prefab(&mut self) -> Result<(), String> {
        let edit = self.prefab_edit.take().ok_or("no prefab is open")?;
        match edit.scene {
            Some(scene) => self.open_scene(&scene),
            None => {
                self.new_scene();
                Ok(())
            }
        }
    }

    /// The overrides an instance in the document makes of its prefab.
    pub fn prefab_overrides(&self, entity: Entity) -> Result<Vec<PrefabOverride>, String> {
        let path = self.authored_path(entity)?;
        let authored = history::entity_at(self.document(), &path).ok_or("no such entity")?;
        Ok(overrides_of(authored))
    }

    /// Writes one of an instance's overrides into the prefab it names, and takes it off the
    /// instance, which then shows it as inherited. One undo step, file and instance together.
    pub fn apply_override(&mut self, entity: Entity, item: &PrefabOverride) -> Result<(), String> {
        let path = self.authored_path(entity)?;
        let authored = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let relative = authored
            .prefab
            .clone()
            .ok_or("the entity is not a prefab instance")?;
        let file = self.asset_root().join(&relative);
        let before = std::fs::read_to_string(&file).map_err(|e| format!("`{relative}`: {e}"))?;
        let prefab: EntityDesc =
            ron::from_str(&before).map_err(|e| format!("`{relative}`: {e}"))?;
        let applied = with(&prefab, &authored, item)?;
        let instance = without(&authored, item)?;
        self.perform(
            Edit::Batch(vec![
                Edit::File {
                    path: PathBuf::from(&relative),
                    before: Some(before),
                    after: Some(crate::prefab::to_ron(&applied)?),
                },
                Edit::Entity {
                    path,
                    before: authored,
                    after: instance,
                },
            ]),
            "Apply to Prefab",
            None,
        )?;
        // Every instance of the file was resolved from what it held.
        self.rebuild();
        Ok(())
    }

    /// Takes one of an instance's overrides off it: the prefab's shows through again.
    pub fn revert_override(&mut self, entity: Entity, item: &PrefabOverride) -> Result<(), String> {
        let path = self.authored_path(entity)?;
        let authored = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let instance = without(&authored, item)?;
        self.perform(
            Edit::Entity {
                path,
                before: authored,
                after: instance,
            },
            "Revert to Prefab",
            None,
        )
    }

    /// Writes a variant of `base` to `path` (both `.ron` files under the asset directory): a
    /// prefab whose root names `base` and overrides nothing yet. One undo step.
    pub fn make_variant(&mut self, base: &Path, path: &Path) -> Result<(), String> {
        let root = self.asset_root().to_path_buf();
        let base_relative = ackee_project::relative_to(base, &root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", base.display()))?;
        let relative = ackee_project::relative_to(path, &root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", path.display()))?;
        if path.extension().is_none_or(|ext| ext != "ron") {
            return Err(format!("`{relative}` is not a `.ron` file"));
        }
        if path.exists() {
            return Err(format!("`{relative}` exists; choose another path"));
        }
        if relative == base_relative {
            return Err("a variant of itself would be a cycle".into());
        }
        // The base must load: a variant of nothing would fail every scene that used it.
        crate::prefab::resolve(
            &EntityDesc {
                prefab: Some(base_relative.clone()),
                ..Default::default()
            },
            &root,
        )
        .map_err(|e| e.to_string())?;
        let variant = EntityDesc {
            prefab: Some(base_relative),
            ..Default::default()
        };
        self.perform(
            Edit::File {
                path: PathBuf::from(relative),
                before: None,
                after: Some(crate::prefab::to_ron(&variant)?),
            },
            "Make Variant",
            None,
        )
    }
}

// ----- Prefabs from the level (Phase 78e) --------------------------------------------------

/// The prefab a prefab file is based on, if it names one (a variant's base).
fn base_of(root: &Path, relative: &str) -> Option<String> {
    let text = std::fs::read_to_string(root.join(relative)).ok()?;
    ron::from_str::<EntityDesc>(&text).ok()?.prefab
}

/// A prefab's chain from itself to the prefab nothing is based on, at most 32 long.
fn chain_of(root: &Path, relative: &str) -> Vec<String> {
    let mut chain = vec![relative.to_owned()];
    while chain.len() < 32
        && let Some(base) = base_of(root, chain.last().expect("not empty"))
    {
        if chain.contains(&base) {
            break;
        }
        chain.push(base);
    }
    chain
}

impl Editor {
    /// Turns the selection into a new prefab at `path` and puts one instance of it in its
    /// place. One entity becomes the prefab's root as it is; several are first grouped under
    /// a new entity at the middle of the bottom of their bounds (as **Group** does), and the
    /// group becomes the root. One undo step.
    pub fn replace_selection_with_new_prefab(&mut self, path: &Path) -> Result<Entity, String> {
        self.require_editing()?;
        let selected: Vec<Entity> = self
            .selected()
            .into_iter()
            .filter(|&e| self.path_of(e).is_some())
            .collect();
        let topmost = self.topmost_paths(&selected)?;
        let steps_before = self.history.undo_steps().count();
        let root = match topmost.len() {
            0 => return Err("select the entities to make a prefab of".into()),
            1 => self.entity_at_path(&topmost[0]).ok_or("no such entity")?,
            _ => self.group_selection()?.ok_or("nothing could be grouped")?,
        };
        let id = self.saved_scene_id(root);
        if let Err(error) = self.make_prefab(root, path, true, false) {
            let made = self.history.undo_steps().count() - steps_before;
            for _ in 0..made {
                let _ = self.undo();
            }
            return Err(error);
        }
        let made = self.history.undo_steps().count() - steps_before;
        self.history.combine_last(made, "Replace with New Prefab");
        self.history.seal();
        let instance = id
            .and_then(|id| self.entity_with_scene_id(id))
            .ok_or("the instance was not found")?;
        self.select(Some(instance));
        Ok(instance)
    }

    /// Replaces each selected entity (with its children) by an instance of `prefab`, where
    /// it stood and with its id, so references to it hold. One undo step.
    pub fn replace_selection_with_prefab(&mut self, prefab: &Path) -> Result<Vec<Entity>, String> {
        self.require_editing()?;
        let root = self.asset_root().to_path_buf();
        let relative = ackee_project::relative_to(prefab, &root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", prefab.display()))?;
        let template = crate::prefab::resolve(
            &EntityDesc {
                prefab: Some(relative.clone()),
                ..Default::default()
            },
            &root,
        )
        .map_err(|e| e.to_string())?;
        let selected = self.selected();
        let paths = self.topmost_paths(&selected)?;
        if paths.is_empty() {
            return Err("select the entities to replace".into());
        }
        let mut steps = Vec::new();
        for path in &paths {
            let before = history::entity_at(self.document(), path)
                .ok_or("no such entity")?
                .clone();
            if before.prefab.as_deref() == Some(relative.as_str()) {
                continue;
            }
            let after = EntityDesc {
                id: before.id,
                name: template.name.as_deref().map(|n| self.unique_name(n)),
                prefab: Some(relative.clone()),
                transform: before.transform,
                ..Default::default()
            };
            self.apply_step(
                &mut steps,
                Edit::Entity {
                    path: path.clone(),
                    before,
                    after,
                },
            )?;
        }
        self.commit(steps, "Replace with Prefab");
        let replaced: Vec<Entity> = paths
            .iter()
            .filter_map(|p| self.entity_at_path(p))
            .collect();
        self.set_selection(replaced.clone());
        Ok(replaced)
    }

    /// Writes an instance's overrides into a new variant at `path` (a prefab based on the
    /// one the instance names, holding what the instance changed) and makes the instance an
    /// instance of the variant with nothing left to override. One undo step: a variant is
    /// edited in the scene view, then kept.
    pub fn save_as_variant(&mut self, entity: Entity, path: &Path) -> Result<(), String> {
        let root = self.asset_root().to_path_buf();
        let relative = ackee_project::relative_to(path, &root)
            .ok_or_else(|| format!("`{}` is outside the asset directory", path.display()))?;
        if path.extension().is_none_or(|ext| ext != "ron") {
            return Err(format!("`{relative}` is not a `.ron` file"));
        }
        if path.exists() {
            return Err(format!("`{relative}` exists; choose another path"));
        }
        let doc_path = self.authored_path(entity)?;
        let authored = history::entity_at(self.document(), &doc_path)
            .ok_or("no such entity")?
            .clone();
        let Some(base) = authored.prefab.clone() else {
            return Err("the entity is not a prefab instance".into());
        };
        if chain_of(&root, &base).contains(&relative) {
            return Err("a variant of itself would be a cycle".into());
        }
        // The variant holds the overrides; the instance keeps its id, name and placement.
        let mut variant = crate::prefab::prefab_from(&authored);
        variant.name = None;
        let instance = EntityDesc {
            id: authored.id,
            name: authored.name.clone(),
            prefab: Some(relative.clone()),
            transform: authored.transform,
            ..Default::default()
        };
        self.perform(
            Edit::Batch(vec![
                Edit::File {
                    path: PathBuf::from(&relative),
                    before: None,
                    after: Some(crate::prefab::to_ron(&variant)?),
                },
                Edit::Entity {
                    path: doc_path,
                    before: authored,
                    after: instance,
                },
            ]),
            "Save as Variant",
            None,
        )
    }

    /// The prefabs in the asset directory of an instance's family: every prefab whose chain
    /// of bases ends at the same prefab as the chain of the one the instance names, that one
    /// included. Sorted by path; what **Switch Variant** offers.
    pub fn prefab_variants(&self, entity: Entity) -> Vec<String> {
        let root = self.asset_root().to_path_buf();
        let Some(named) = self.instance(entity).and_then(|d| d.prefab.clone()) else {
            return Vec::new();
        };
        let Some(family) = chain_of(&root, &named).last().cloned() else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                if !name.ends_with(".ron") {
                    continue;
                }
                let Some(relative) = ackee_project::relative_to(&path, &root) else {
                    continue;
                };
                if relative == family
                    || (base_of(&root, &relative).is_some()
                        && chain_of(&root, &relative).last() == Some(&family))
                {
                    found.push(relative);
                }
            }
        }
        found.sort();
        found
    }

    /// Makes an instance one of another prefab of its family (see
    /// [`Self::prefab_variants`]), keeping its place and its own overrides.
    pub fn switch_variant(&mut self, entity: Entity, variant: &str) -> Result<(), String> {
        if !self.prefab_variants(entity).iter().any(|v| v == variant) {
            return Err(format!(
                "`{variant}` is not in the family of the instance's prefab"
            ));
        }
        let path = self.authored_path(entity)?;
        let before = history::entity_at(self.document(), &path)
            .ok_or("no such entity")?
            .clone();
        let after = EntityDesc {
            prefab: Some(variant.to_owned()),
            ..before.clone()
        };
        self.perform(
            Edit::Entity {
                path,
                before,
                after,
            },
            "Switch Variant",
            None,
        )
    }

    /// Writes every override an instance makes into the prefab (or variant) it names, so
    /// what was edited in the scene view becomes the prefab's. One undo step.
    pub fn apply_all_overrides(&mut self, entity: Entity) -> Result<usize, String> {
        let items = self.prefab_overrides(entity)?;
        if items.is_empty() {
            return Ok(0);
        }
        let steps_before = self.history.undo_steps().count();
        for item in &items {
            if let Err(error) = self.apply_override(entity, item) {
                let made = self.history.undo_steps().count() - steps_before;
                for _ in 0..made {
                    let _ = self.undo();
                }
                return Err(error);
            }
        }
        let made = self.history.undo_steps().count() - steps_before;
        self.history.combine_last(made, "Apply All to Prefab");
        self.history.seal();
        Ok(items.len())
    }
}
