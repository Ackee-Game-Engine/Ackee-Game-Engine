//! The asset database in the editor (Phase 73): the registry of the asset directory, kept up to
//! date by the editor's file watcher and after its own file operations, and what the content
//! browser asks of it -- renames and moves as one undo step with redirects, the reference
//! viewer, the size map, collections and filters, bulk edits, "find unused" and the validation
//! rules for the Problems panel.
//!
//! Everything here is headless: the content browser draws it, the MCP server calls it, and the
//! tests drive it through an [`Editor`] without a window.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_engine::assetdb::registry::Changes;
use ackee_engine::assetdb::{
    self, AssetRecord, FileChange, Problem, Query, Registry, SizeNode, ops, validate,
};
use ackee_engine::scene::format::ModelSettings;
use ackee_engine::scene::texture_settings::TextureSettings;
use serde::{Deserialize, Serialize};

use crate::editor::Editor;
use crate::history::Edit;

/// How often the file watcher looks at the asset directory.
pub const POLL: Duration = Duration::from_secs(2);
/// The project's collections, beside its `ackee.toml`, so a team shares them.
pub const COLLECTIONS_FILE: &str = "collections.ron";

/// The registry and what the editor keeps beside it.
#[derive(Debug)]
pub struct AssetDatabase {
    registry: Registry,
    index: Option<PathBuf>,
    polled: Instant,
    /// The editor changed files (an undo step, a file edit) since the last refresh, so the next
    /// question refreshes first rather than waiting for the poll.
    pub(crate) dirty: bool,
    /// The reference checks and the `[assets]` rules, as of the last refresh.
    problems: Vec<Problem>,
}

/// A named set of assets: a fixed list, or a query saved to run again (73c).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Collection {
    /// These assets, by path.
    Fixed(Vec<String>),
    /// Whatever matches, each time it is opened.
    Saved(Query),
}

/// The project's collections, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collections {
    pub collections: BTreeMap<String, Collection>,
}

/// One property set on many assets at once (73c).
#[derive(Debug, Clone, PartialEq)]
pub enum BulkEdit {
    AddTag(String),
    RemoveTag(String),
    /// An SPDX expression, or `None` to take the licence away.
    SetLicence(Option<String>),
    /// A field of each texture's `<texture>.texture.ron`, as JSON: `max_size` =
    /// `{"full": 2048}`, `compression` = `"Bc7"`, `flip_green` = `true`.
    TextureSetting {
        field: String,
        value: serde_json::Value,
    },
    /// A field of each model's `<model>.model.ron`, as JSON: `virtual` = `true`,
    /// `lod_fade` = `0.2`.
    ModelSetting {
        field: String,
        value: serde_json::Value,
    },
}

/// One asset in the reference viewer, with what it leads to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefNode {
    pub path: String,
    pub kind: String,
    /// Whether the reference that leads here is hard.
    pub hard: bool,
    pub children: Vec<RefNode>,
}

/// An asset's references both ways (73c): what refers to it on the left, what it refers to on
/// the right, each as deep as asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReferenceGraph {
    pub asset: String,
    pub referencers: Vec<RefNode>,
    pub dependencies: Vec<RefNode>,
}

/// What a rename or move did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveOutcome {
    /// Where the asset is now.
    pub path: PathBuf,
    /// Files whose references were rewritten (the open scene, rewritten in memory, left out).
    pub updated: Vec<PathBuf>,
    /// Redirects left at old paths.
    pub redirects: usize,
    /// Entities of the open scene whose references changed.
    pub entities: usize,
}

impl Editor {
    /// The asset database, current with what the editor itself wrote.
    fn asset_database(&mut self) -> Result<&mut AssetDatabase, String> {
        if self.open_asset_database()?.dirty {
            self.refresh_asset_db()?;
        }
        self.open_asset_database()
    }

    /// The asset database, opened (or opened again for another asset directory) on first use.
    fn open_asset_database(&mut self) -> Result<&mut AssetDatabase, String> {
        let root = self.asset_root().to_path_buf();
        let stale = self
            .asset_db
            .as_ref()
            .is_none_or(|db| db.registry.root != root);
        if stale {
            let index = self.project().map(|p| assetdb::index_path(&p.dir));
            let registry = Registry::open(&root, index.as_deref())?;
            let mut db = AssetDatabase {
                registry,
                index,
                polled: Instant::now(),
                dirty: false,
                problems: Vec::new(),
            };
            db.problems = self.problems_of(&db.registry);
            if let Some(index) = &db.index {
                let _ = db.registry.save(index);
            }
            self.asset_db = Some(db);
        }
        Ok(self.asset_db.as_mut().expect("opened above"))
    }

    fn problems_of(&self, registry: &Registry) -> Vec<Problem> {
        let rules = self
            .project()
            .map(|p| p.manifest.assets.clone())
            .unwrap_or_default();
        let mut problems = validate::check_references(registry);
        problems.extend(validate::validate(registry, &rules));
        problems
    }

    /// The registry of the asset directory, refreshed if it was never opened.
    pub fn asset_registry(&mut self) -> Result<&Registry, String> {
        Ok(&self.asset_database()?.registry)
    }

    /// The editor's file watcher for the asset database: at most every [`POLL`], brings the
    /// registry up to date with the disk and runs the rules again over what changed. Returns
    /// what changed, when anything did.
    pub fn poll_asset_db(&mut self) -> Option<Changes> {
        let due = self
            .asset_db
            .as_ref()
            .is_none_or(|db| db.polled.elapsed() >= POLL);
        if !due {
            return None;
        }
        self.refresh_asset_db().ok().filter(|c| !c.is_empty())
    }

    /// Brings the registry up to date now: after a file operation, or when a file was saved.
    pub fn refresh_asset_db(&mut self) -> Result<Changes, String> {
        let db = self.open_asset_database()?;
        let changes = db.registry.refresh()?;
        db.polled = Instant::now();
        db.dirty = false;
        if !changes.is_empty() {
            let registry = std::mem::take(&mut self.asset_db.as_mut().expect("open").registry);
            let problems = self.problems_of(&registry);
            let db = self.asset_db.as_mut().expect("open");
            db.registry = registry;
            db.problems = problems;
            if let Some(index) = &db.index {
                let _ = db.registry.save(index);
            }
        }
        Ok(changes)
    }

    /// What the reference checks and the `[assets]` rules found, as of the last refresh: the
    /// Problems panel's asset rows, each with its asset and fix.
    pub fn asset_problems(&mut self) -> Vec<Problem> {
        match self.asset_database() {
            Ok(db) => db.problems.clone(),
            Err(_) => Vec::new(),
        }
    }

    /// The rules over one asset, run now: what the editor runs when it saves one.
    pub fn validate_asset(&mut self, path: &Path) -> Result<Vec<Problem>, String> {
        self.refresh_asset_db()?;
        let name = self.asset_name(path)?;
        let rules = self
            .project()
            .map(|p| p.manifest.assets.clone())
            .unwrap_or_default();
        let registry = &self.asset_database()?.registry;
        let mut problems: Vec<Problem> = validate::check_references(registry)
            .into_iter()
            .filter(|p| p.asset == name)
            .collect();
        problems.extend(validate::validate_asset(registry, &name, &rules));
        Ok(problems)
    }

    /// An absolute path or asset name as an asset name.
    fn asset_name(&self, path: &Path) -> Result<String, String> {
        let full = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.asset_root().join(path)
        };
        full.strip_prefix(self.asset_root())
            .map(|relative| relative.to_string_lossy().replace('\\', "/"))
            .map_err(|_| format!("`{}` is not in the asset directory", path.display()))
    }

    /// Searches the registry (73c's filters: words, types, tags, licences, a folder).
    pub fn find_assets(&mut self, query: &Query) -> Result<Vec<AssetRecord>, String> {
        Ok(self
            .asset_database()?
            .registry
            .find(query)
            .into_iter()
            .cloned()
            .collect())
    }

    /// The reference viewer (73c): what refers to `path` and what it refers to, `depth` levels
    /// each way. Each asset appears once on each side, at the first depth it is met.
    pub fn reference_graph(&mut self, path: &Path, depth: usize) -> Result<ReferenceGraph, String> {
        let name = self.asset_name(path)?;
        let registry = &self.asset_database()?.registry;
        if registry.get(&name).is_none() {
            return Err(format!("`{name}` is not an asset"));
        }
        let mut seen = BTreeSet::from([name.clone()]);
        let referencers = tree(registry, &name, depth, &mut seen, &|r, n| r.dependents(n));
        let mut seen = BTreeSet::from([name.clone()]);
        let dependencies = tree(registry, &name, depth, &mut seen, &|r, n| r.references(n));
        Ok(ReferenceGraph {
            asset: name,
            referencers,
            dependencies,
        })
    }

    /// The size map under an asset or a level (73c): its cooked bytes and video memory and
    /// everything's it brings in, measured by the last cook or estimated from the sources.
    pub fn asset_size_map(&mut self, path: &Path) -> Result<SizeNode, String> {
        let name = self.asset_name(path)?;
        self.asset_database()?
            .registry
            .size_map(&name)
            .ok_or_else(|| format!("`{name}` is not an asset"))
    }

    /// "Find unused" (73c): assets nothing reaches from a scene, the project's `[game]` files,
    /// a graph, the project's code, or a redirect.
    pub fn unused_assets(&mut self) -> Result<Vec<String>, String> {
        let mut roots = BTreeSet::new();
        if let Some(scene) = self.scene_path().map(Path::to_path_buf)
            && let Ok(name) = self.asset_name(&scene)
        {
            roots.insert(name);
        }
        if let Some(project) = self.project().cloned() {
            for file in [project.scene_path(), project.input_path()]
                .into_iter()
                .flatten()
            {
                if let Ok(name) = self.asset_name(&ackee_project::normalize(&file).unwrap_or(file))
                {
                    roots.insert(name);
                }
            }
            let code = ops::code_references(&project.dir);
            let prefix = ackee_project::relative_to(self.asset_root(), &project.dir)
                .map(|p| format!("{p}/"));
            for reference in code {
                if let Some(prefix) = &prefix
                    && let Some(stripped) = reference.strip_prefix(prefix.as_str())
                {
                    roots.insert(stripped.to_owned());
                }
                roots.insert(reference);
            }
        }
        Ok(self.asset_database()?.registry.unused(&roots))
    }

    /// Renames or moves an asset or a folder (`to` is a path in the asset directory, or a new
    /// file name beside it) as **one undo step** (73a): the files move with their side-cars,
    /// every file that refers to them is rewritten -- and the open scene in memory, so its
    /// unsaved edits stay -- the asset's id is written down where it was only derived, and a
    /// redirect is left at each old path.
    pub fn move_asset(&mut self, from: &Path, to: &Path) -> Result<MoveOutcome, String> {
        self.require_editing()?;
        let old = self.asset_name(from)?;
        let new = self.asset_name(to)?;
        let scene = self
            .scene_path()
            .map(Path::to_path_buf)
            .and_then(|scene| self.asset_name(&scene).ok());
        if let Some(scene) = &scene
            && (*scene == old || scene.starts_with(&format!("{old}/")))
        {
            return Err(
                "the open scene cannot be renamed while it is open; save it under the new name \
                 instead"
                    .into(),
            );
        }
        self.refresh_asset_db()?;
        let skip: Vec<String> = scene.iter().cloned().collect();
        let plan = ops::plan_move(&self.asset_database()?.registry, &old, &new, &skip)?;
        if plan.moves.is_empty() {
            return Ok(MoveOutcome {
                path: self.asset_root().join(&new),
                updated: Vec::new(),
                redirects: 0,
                entities: 0,
            });
        }
        let mut edits: Vec<Edit> = plan
            .moves
            .iter()
            .map(|(from, to)| Edit::Rename {
                from: from.into(),
                to: to.into(),
            })
            .collect();
        edits.extend(plan.changes.iter().map(file_edit));
        // The open scene, in memory: its unsaved edits stay, and saving writes the new names.
        let mut entities = 0;
        for index in 0..self.document().entities.len() {
            let before = self.document().entities[index].clone();
            let text = ron::to_string(&before).map_err(|e| e.to_string())?;
            let mut rewritten = text.clone();
            for (from, to) in &plan.renamed {
                rewritten = assetdb::refs::rewrite_root_references(&rewritten, from, to);
            }
            if rewritten != text {
                let after = ron::from_str(&rewritten).map_err(|e| e.to_string())?;
                edits.push(Edit::Entity {
                    path: vec![index],
                    before,
                    after,
                });
                entities += 1;
            }
        }
        let label = match crate::assets::classify(&self.asset_root().join(&old))
            == crate::assets::AssetKind::Folder
        {
            true => "Move Folder",
            false if assetdb::refs::folder_of(&old) == assetdb::refs::folder_of(&new) => {
                "Rename Asset"
            }
            false => "Move Asset",
        };
        self.perform_batch(edits, label, None)?;
        self.history.seal();
        self.refresh_asset_db()?;
        let root = self.asset_root().to_path_buf();
        Ok(MoveOutcome {
            path: root.join(&new),
            updated: plan.updated().iter().map(|p| root.join(p)).collect(),
            redirects: plan.renamed.len(),
            entities,
        })
    }

    /// Rewrites every reference to a redirected path and removes the redirects, as one undo
    /// step: what `ackee assets fix-redirects` does, for the asset directory (the project's
    /// code is left to the command, which is not undoable).
    pub fn fix_redirects(&mut self) -> Result<usize, String> {
        self.require_editing()?;
        self.refresh_asset_db()?;
        let plan = ops::plan_fix_redirects(&self.asset_database()?.registry, None);
        let removed = plan.removed.len();
        let edits: Vec<Edit> = plan.changes.iter().map(file_edit).collect();
        if edits.is_empty() {
            return Ok(0);
        }
        self.perform_batch(edits, "Fix Redirects", None)?;
        self.history.seal();
        self.refresh_asset_db()?;
        Ok(removed)
    }

    /// Sets one property on many assets as **one undo step** (73c): tags or a licence on any
    /// asset, a field of a texture's or a model's settings. Returns how many files changed.
    pub fn edit_assets(&mut self, paths: &[PathBuf], edit: &BulkEdit) -> Result<usize, String> {
        self.require_editing()?;
        self.refresh_asset_db()?;
        let names: Vec<String> = paths
            .iter()
            .map(|p| self.asset_name(p))
            .collect::<Result<_, _>>()?;
        let changes: Vec<FileChange> = match edit {
            BulkEdit::AddTag(tag) | BulkEdit::RemoveTag(tag) => {
                let tag = tag.trim().to_owned();
                if tag.is_empty() {
                    return Err("a tag needs a name".into());
                }
                let add = matches!(edit, BulkEdit::AddTag(_));
                ops::plan_meta_edit(&self.asset_database()?.registry, &names, &|meta| {
                    meta.tags.retain(|t| *t != tag);
                    if add {
                        meta.tags.push(tag.clone());
                        meta.tags.sort();
                    }
                })?
            }
            BulkEdit::SetLicence(licence) => {
                let licence = licence.as_deref().map(str::trim).filter(|l| !l.is_empty());
                if let Some(licence) = licence {
                    crate::import::Licence {
                        licence: licence.to_owned(),
                        ..Default::default()
                    }
                    .validate()?;
                }
                ops::plan_meta_edit(&self.asset_database()?.registry, &names, &|meta| {
                    meta.licence = licence.map(str::to_owned);
                })?
            }
            BulkEdit::TextureSetting { field, value } => {
                let mut out = Vec::new();
                for name in &names {
                    let texture = self.asset_root().join(name);
                    let settings =
                        TextureSettings::load_for(&texture).map_err(|e| e.to_string())?;
                    let settings: TextureSettings = with_field(&settings, field, value)
                        .map_err(|e| format!("`{name}`: {e}"))?;
                    settings.validate()?;
                    let file = TextureSettings::path_for(&texture);
                    let after = (!settings.is_default()).then(|| settings.to_ron());
                    out.push(FileChange {
                        path: self.asset_name(&file)?,
                        before: std::fs::read_to_string(&file).ok(),
                        after,
                    });
                }
                out
            }
            BulkEdit::ModelSetting { field, value } => {
                let mut out = Vec::new();
                for name in &names {
                    let model = self.asset_root().join(name);
                    let settings = ModelSettings::load_for(&model).map_err(|e| e.to_string())?;
                    let settings: ModelSettings = with_field(&settings, field, value)
                        .map_err(|e| format!("`{name}`: {e}"))?;
                    let file = ModelSettings::path_for(&model);
                    let after = (settings != ModelSettings::default()).then(|| settings.to_ron());
                    out.push(FileChange {
                        path: self.asset_name(&file)?,
                        before: std::fs::read_to_string(&file).ok(),
                        after,
                    });
                }
                out
            }
        };
        let edits: Vec<Edit> = changes
            .iter()
            .filter(|c| c.before != c.after)
            .map(file_edit)
            .collect();
        let count = edits.len();
        if count == 0 {
            return Ok(0);
        }
        let label = format!(
            "Edit {} Asset{}",
            names.len(),
            if names.len() == 1 { "" } else { "s" }
        );
        self.perform_batch(edits, &label, None)?;
        self.history.seal();
        self.refresh_asset_db()?;
        Ok(count)
    }

    /// Where the project's collections are kept: `collections.ron` beside `ackee.toml`, or in
    /// the asset directory's `.ackee` without a project.
    pub fn collections_path(&self) -> PathBuf {
        match self.project() {
            Some(project) => project.dir.join(COLLECTIONS_FILE),
            None => self.asset_root().join(".ackee").join(COLLECTIONS_FILE),
        }
    }

    pub fn collections(&self) -> Collections {
        std::fs::read_to_string(self.collections_path())
            .ok()
            .and_then(|text| ron::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the collections. Not an undo step: a collection is a view of the assets, not a
    /// change to any.
    pub fn save_collections(&self, collections: &Collections) -> Result<(), String> {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        let text = ron::ser::to_string_pretty(collections, config).map_err(|e| e.to_string())?;
        assetdb::registry::write_atomically(&self.collections_path(), text.as_bytes())
    }

    /// Adds a collection, or replaces the one of that name.
    pub fn set_collection(&self, name: &str, collection: Collection) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("a collection needs a name".into());
        }
        let mut collections = self.collections();
        collections.collections.insert(name.to_owned(), collection);
        self.save_collections(&collections)
    }

    pub fn remove_collection(&self, name: &str) -> Result<(), String> {
        let mut collections = self.collections();
        collections.collections.remove(name);
        self.save_collections(&collections)
    }

    /// What a collection holds now: its list (assets that are gone left out), or what its
    /// query matches.
    pub fn collection_assets(&mut self, name: &str) -> Result<Vec<String>, String> {
        let collection = self
            .collections()
            .collections
            .remove(name)
            .ok_or_else(|| format!("there is no collection `{name}`"))?;
        let registry = &self.asset_database()?.registry;
        Ok(match collection {
            Collection::Fixed(paths) => paths
                .into_iter()
                .filter(|p| registry.get(p).is_some())
                .collect(),
            Collection::Saved(query) => registry
                .find(&query)
                .iter()
                .map(|r| r.path.clone())
                .collect(),
        })
    }
}

fn file_edit(change: &FileChange) -> Edit {
    Edit::File {
        path: change.path.clone().into(),
        before: change.before.clone(),
        after: change.after.clone(),
    }
}

/// Where the reference viewer goes from an asset: its referencers, or what it refers to, each
/// with whether the reference is hard.
type Neighbours = dyn Fn(&Registry, &str) -> Vec<(String, bool)>;

fn tree(
    registry: &Registry,
    name: &str,
    depth: usize,
    seen: &mut BTreeSet<String>,
    next: &Neighbours,
) -> Vec<RefNode> {
    if depth == 0 {
        return Vec::new();
    }
    let mut level: Vec<(String, bool)> = next(registry, name)
        .into_iter()
        .filter(|(path, _)| seen.insert(path.clone()))
        .collect();
    level.sort();
    level
        .into_iter()
        .map(|(path, hard)| RefNode {
            kind: registry
                .get(&path)
                .map_or_else(|| "File".to_owned(), |r| r.kind.clone()),
            children: tree(registry, &path, depth - 1, seen, next),
            hard,
            path,
        })
        .collect()
}

/// `value` with one field set, through JSON: the settings types' own serde says what the field
/// takes, so a wrong value is refused with serde's message.
fn with_field<T: Serialize + serde::de::DeserializeOwned>(
    value: &T,
    field: &str,
    to: &serde_json::Value,
) -> Result<T, String> {
    let mut json = serde_json::to_value(value).map_err(|e| e.to_string())?;
    let object = json
        .as_object_mut()
        .ok_or("these settings are not a set of fields")?;
    object.insert(field.to_owned(), to.clone());
    serde_json::from_value(json).map_err(|e| format!("`{field}`: {e}"))
}
