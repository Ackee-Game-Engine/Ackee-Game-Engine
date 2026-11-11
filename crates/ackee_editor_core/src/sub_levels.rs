//! Sub-levels in the editor (Phase 43b): a persistent scene and the scene files it lists as
//! its sub-levels, opened together and each saved to its own file.
//!
//! **One document, tagged.** The sub-levels' entities join the persistent scene's in the one
//! document every edit, undo step and view already works on, each top-level entity tagged with
//! the level it is saved to ([`EntityDesc::level`]). Their ids (and the entity references their
//! properties hold) are put in the level's namespace as an added scene's are at run time
//! (`ackee_scene::ids`), so two files that both have an entity 7 stay apart; they are taken out
//! again when the level is written. New entities get ids no level's file has yet, so they can
//! go to any of them. References between levels are not kept: at run time each level resolves
//! its own.
//!
//! **Each file only when it changed.** Saving splits the document by level and writes a file
//! only where what it would hold differs from what it holds: moving an entity from one level to
//! another and saving touches exactly those two files.
//!
//! New top-level entities go to the active level, which the outliner names.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use ackee_engine::ecs::Entity;
use ackee_engine::scene::format::{EntityDesc, SceneFile};
use ackee_engine::scene::ids::{NAMESPACE_SHIFT, RUNTIME_IDS_START, namespaced};

use crate::editor::Editor;
use crate::history::{self, Edit};

/// A sub-level the editor holds: its file and what it says besides its entities.
#[derive(Debug, Clone, PartialEq)]
pub struct SubLevelFile {
    pub path: PathBuf,
    /// Its environment and globals, written back as they were.
    pub settings: SceneFile,
}

/// The id an entity has in its own file: out of its level's namespace.
fn local_id(id: u64) -> u64 {
    id & ((1 << NAMESPACE_SHIFT) - 1)
}

/// Whether `id` is an authored one (in any namespace).
fn is_authored(id: u64) -> bool {
    id != 0 && local_id(id) < RUNTIME_IDS_START
}

impl Editor {
    /// The sub-levels of the open scene, in its order: level `k` is the `k - 1`th.
    pub fn sub_levels(&self) -> &[SubLevelFile] {
        &self.sub_level_files
    }

    /// The level new top-level entities go to: 0 the persistent scene, `k` its `k`th sub-level.
    pub fn active_level(&self) -> u32 {
        self.active_level
    }

    pub fn set_active_level(&mut self, level: u32) -> Result<(), String> {
        if level as usize > self.sub_level_files.len() {
            return Err(format!("the scene has no level {level}"));
        }
        self.active_level = level;
        Ok(())
    }

    /// A level's name as the outliner shows it: its file's name without `.ron`.
    pub fn level_name(&self, level: u32) -> String {
        let path = match level {
            0 => self.path.clone(),
            k => self
                .sub_level_files
                .get(k as usize - 1)
                .map(|s| s.path.clone()),
        };
        path.and_then(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().trim_end_matches(".ron").to_owned())
        })
        .unwrap_or_else(|| "Untitled".to_owned())
    }

    /// The level an entity is saved to: its top-level ancestor's.
    pub fn level_of(&self, entity: Entity) -> Option<u32> {
        let path = self.authored_path(entity).ok()?;
        self.document.entities.get(*path.first()?).map(|d| d.level)
    }

    /// One more than the largest authored id any level's file has.
    pub(crate) fn next_local_id(&self) -> u64 {
        let mut next = 1;
        for entity in &self.document.entities {
            entity.visit(&mut |e| {
                if let Some(id) = e.id.filter(|&id| is_authored(id)) {
                    next = next.max(local_id(id) + 1);
                }
            });
        }
        next
    }

    /// Reads the open scene's sub-levels into the document: called when a scene is opened.
    pub(crate) fn merge_sub_levels(&mut self) -> Result<(), String> {
        self.sub_level_files.clear();
        self.active_level = 0;
        for (i, sub) in self.document.sub_levels.clone().iter().enumerate() {
            let level = i as u32 + 1;
            let path = self.asset_root.join(&sub.path);
            let mut file =
                SceneFile::load(&path).map_err(|e| format!("sub-level `{}`: {e}", sub.path))?;
            file.assign_missing_ids();
            for mut entity in file.entities.iter().cloned() {
                let into = &mut |id: u64| namespaced(id, u64::from(level));
                entity.visit_mut(&mut |e| e.id = e.id.map(&mut *into));
                self.map_entity_refs(&mut entity, into);
                entity.level = level;
                self.document.entities.push(entity);
            }
            self.sub_level_files.push(SubLevelFile {
                path,
                settings: file.clone_settings(),
            });
        }
        Ok(())
    }

    /// The files the document is saved to and what each would hold: the persistent scene at
    /// `path`, then each sub-level.
    pub fn level_files(&self, path: &Path) -> Vec<(PathBuf, SceneFile)> {
        let mut files = Vec::new();
        for level in 0..=self.sub_level_files.len() as u32 {
            let (file, mut scene) = match level {
                0 => (
                    path.to_path_buf(),
                    SceneFile {
                        added_scenes: self.document.added_scenes.clone(),
                        ..self.document.clone_settings()
                    },
                ),
                k => {
                    let sub = &self.sub_level_files[k as usize - 1];
                    (sub.path.clone(), sub.settings.clone())
                }
            };
            // Ids are unique across the document, so their local parts are within a level
            // unless an entity moved here keeps one the level had; that one gets a free id.
            let mut taken = BTreeSet::new();
            let mut renamed = HashMap::new();
            let mut next = self.next_local_id();
            let mut entities: Vec<EntityDesc> = self
                .document
                .entities
                .iter()
                .filter(|e| e.level == level)
                .cloned()
                .collect();
            for entity in &mut entities {
                entity.level = 0;
                entity.visit_mut(&mut |e| {
                    let Some(id) = e.id.filter(|&id| is_authored(id)) else {
                        return;
                    };
                    let mut local = local_id(id);
                    if !taken.insert(local) {
                        local = next;
                        next += 1;
                        taken.insert(local);
                    }
                    renamed.insert(id, local);
                    e.id = Some(local);
                });
            }
            for entity in &mut entities {
                self.map_entity_refs(entity, &mut |id| {
                    renamed
                        .get(&id)
                        .copied()
                        .unwrap_or_else(|| if is_authored(id) { local_id(id) } else { id })
                });
            }
            scene.entities = entities;
            files.push((file, scene));
        }
        files
    }

    /// Writes each level's file where what it would hold differs from what it holds. The
    /// files written.
    ///
    /// A level file's `//@` header (its asset id, tags and reference ids, Phase 73a) is kept:
    /// the scene is what changed, not the asset's identity.
    pub(crate) fn save_levels(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        let mut written = Vec::new();
        for (file, scene) in self.level_files(path) {
            let old = std::fs::read_to_string(&file).ok();
            let body = scene.to_ron();
            let text = ackee_engine::assetdb::keep_header(old.as_deref(), &body);
            if old.as_deref() == Some(text.as_str()) {
                continue;
            }
            if text == body {
                scene.save(&file).map_err(|e| e.to_string())?;
            } else {
                ackee_engine::assetdb::registry::write_atomically(&file, text.as_bytes())?;
            }
            written.push(file);
        }
        Ok(written)
    }

    /// Moves a top-level entity (and everything under it) to another level, as an undo step.
    /// Its ids, and the references within it, go into the new level's namespace.
    pub fn move_to_level(&mut self, entity: Entity, level: u32) -> Result<(), String> {
        if level as usize > self.sub_level_files.len() {
            return Err(format!("the scene has no level {level}"));
        }
        let path = self.authored_path(entity)?;
        if path.len() != 1 {
            return Err("only a top-level entity is in a level of its own".into());
        }
        let before = history::entity_at(&self.document, &path)
            .expect("the document has the entity")
            .clone();
        if before.level == level {
            return Ok(());
        }
        let mut after = before.clone();
        after.level = level;
        let mut renamed = HashMap::new();
        after.visit_mut(&mut |e| {
            if let Some(id) = e.id.filter(|&id| is_authored(id)) {
                let moved = namespaced(local_id(id), u64::from(level));
                renamed.insert(id, moved);
                e.id = Some(moved);
            }
        });
        self.map_entity_refs(&mut after, &mut |id| {
            renamed.get(&id).copied().unwrap_or(id)
        });
        // An id the level already has: the entity takes a fresh one.
        let mut existing = BTreeSet::new();
        for (i, other) in self.document.entities.iter().enumerate() {
            if i != path[0] {
                other.visit(&mut |e| existing.extend(e.id));
            }
        }
        let mut next = self.next_local_id();
        let mut clashes = HashMap::new();
        after.visit_mut(&mut |e| {
            if let Some(id) = e.id
                && existing.contains(&id)
            {
                let fresh = namespaced(next, u64::from(level));
                next += 1;
                clashes.insert(id, fresh);
                e.id = Some(fresh);
            }
        });
        self.map_entity_refs(&mut after, &mut |id| {
            clashes.get(&id).copied().unwrap_or(id)
        });
        let label = format!("Move to {}", self.level_name(level));
        self.perform(
            Edit::Entity {
                path,
                before,
                after,
            },
            &label,
            None,
        )
    }
}
