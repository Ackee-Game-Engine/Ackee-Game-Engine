//! The registry: one record per asset under the asset root -- its id, type, tags, licence,
//! dependencies, sizes -- kept in an index and refreshed from the disk incrementally.
//!
//! A refresh stats every file and reads only those whose size or modification time changed, or
//! that are new; what a record says about the rest of the project (its dependencies resolved
//! against the files that exist, its licence from the `LICENSES.md` above it, its id against
//! duplicates) is worked out again for every record after each refresh, which is what makes an
//! incremental refresh equal a full rebuild.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::facts::{self, Facts};
use crate::id::{AssetId, content_hash};
use crate::meta::{self, AssetMeta, META_SUFFIX, REDIRECT_SUFFIX};
use crate::refs::{self, Quoted};

/// Bumped when a record's contents change meaning, so an old index is rebuilt, not misread.
pub const INDEX_VERSION: u32 = 1;
/// The licence file a folder's assets are credited in.
pub const LICENCE_FILE: &str = "LICENSES.md";
/// Text assets larger than this are not read for references.
const MAX_TEXT: u64 = 64 * 1024 * 1024;
/// How many redirects a path may go through before the chain is called a loop.
const MAX_REDIRECTS: usize = 32;

/// When a file was last seen as it is: its size and modification time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    /// Nanoseconds since the Unix epoch.
    pub modified: u64,
}

impl Stamp {
    fn of(metadata: &std::fs::Metadata) -> Self {
        Self {
            size: metadata.len(),
            modified: metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as u64),
        }
    }
}

/// One asset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetRecord {
    /// Its name: relative to the asset root, forward slashes.
    pub path: String,
    pub id: AssetId,
    /// Whether the id is written down (a header or a side-car) rather than derived from the
    /// path.
    pub id_stored: bool,
    /// Another asset that holds the same stored id first (in path order), which makes this
    /// one's id derived until one of them is given a new id: a file copied with its header.
    pub duplicate_of: Option<String>,
    /// Its type, as the content browser labels it.
    pub kind: String,
    pub tags: Vec<String>,
    /// Its licence: its meta's, or what the `LICENSES.md` row that names it says.
    pub licence: Option<String>,
    /// Where it came from, when it came from outside: its meta's `source`, or the web address
    /// in its `LICENSES.md` row.
    pub source: Option<String>,
    /// Whether a `LICENSES.md` row names it.
    pub credited: bool,
    /// What it needs to load: assets it names (and its side-cars).
    pub hard: Vec<String>,
    /// What it names but loads on demand: a graph's or a data table's assets.
    pub soft: Vec<String>,
    /// The reference ids its meta records.
    pub refs: BTreeMap<String, AssetId>,
    /// Bytes on disk.
    pub disk_size: u64,
    /// SHA-256 of its bytes without a header.
    pub hash: String,
    pub facts: Facts,
    /// The quoted strings that could be paths, with their lines: what `hard` and `soft` are
    /// resolved from.
    pub quoted: Vec<Quoted>,
    /// Why its header or side-car does not read.
    pub meta_error: Option<String>,
    pub stamp: Stamp,
    /// Its side-car's stamp, where it has one.
    pub meta_stamp: Option<Stamp>,
    /// Its meta as read (a header or a side-car), before anything was resolved against it.
    pub meta: AssetMeta,
}

impl AssetRecord {
    /// Every asset it names, hard then soft.
    pub fn dependencies(&self) -> impl Iterator<Item = &String> {
        self.hard.iter().chain(&self.soft)
    }
}

/// A rename's trace at the old path: `<old>.redirect.ron`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Redirect {
    /// The new path, as other assets write it.
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<AssetId>,
}

impl Redirect {
    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::new().struct_names(false);
        let mut text = ron::ser::to_string_pretty(self, config).expect("a redirect serializes");
        text.push('\n');
        text
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }
}

/// What a cook measured of an asset, valid while its hash is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CookedSize {
    pub hash: String,
    /// The bytes of every pack entry the asset cooked to, before the pack compresses them.
    pub bytes: u64,
    /// The video memory those entries take once loaded: textures, models, environments.
    pub video_memory: u64,
}

/// What a path names now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    Asset(String),
    /// It was renamed: the redirects lead to `to`, which is there.
    Redirected {
        to: String,
    },
    /// Nothing there, and no redirect leads anywhere.
    Missing,
}

/// What a refresh found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    /// Redirects added, changed or removed.
    pub redirects: bool,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
            && self.changed.is_empty()
            && self.removed.is_empty()
            && !self.redirects
    }
}

/// A search over the registry: every field must match; empty fields match everything.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Query {
    /// Words that must each be in the path (case aside).
    pub text: String,
    /// Types, any of which matches (case aside).
    pub kinds: Vec<String>,
    /// Tags, all of which the asset must have.
    pub tags: Vec<String>,
    /// Licences, any of which matches; `none` matches an asset without one.
    pub licences: Vec<String>,
    /// Only under this folder.
    pub folder: Option<String>,
}

impl Query {
    pub fn text(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            ..Self::default()
        }
    }
}

/// One asset of a size map, with what it brings in beneath it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SizeNode {
    pub path: String,
    pub kind: String,
    /// Its own cooked bytes: measured by the last cook, or its size on disk until one.
    pub cooked_bytes: u64,
    /// Its own video memory: measured by the last cook, or estimated from the source.
    pub video_memory: u64,
    /// Whether both came from a cook.
    pub measured: bool,
    /// Itself and everything under it.
    pub total_cooked_bytes: u64,
    pub total_video_memory: u64,
    /// What it brings in that nothing before it in the walk did, largest video memory first.
    pub children: Vec<SizeNode>,
}

/// The on-disk index.
#[derive(Serialize, Deserialize)]
struct Index {
    version: u32,
    assets: BTreeMap<String, AssetRecord>,
    side_cars: BTreeMap<String, (Stamp, Result<AssetMeta, String>)>,
    redirects: BTreeMap<String, (Stamp, Result<Redirect, String>)>,
    cooked: BTreeMap<String, CookedSize>,
}

/// The asset registry of one asset directory.
#[derive(Debug, Clone, Default)]
pub struct Registry {
    pub root: PathBuf,
    pub assets: BTreeMap<String, AssetRecord>,
    /// Redirects by the path they were left at; a redirect that does not read is an error.
    pub redirects: BTreeMap<String, Result<Redirect, String>>,
    /// What the last cook measured, by asset.
    pub cooked: BTreeMap<String, CookedSize>,
    side_cars: BTreeMap<String, (Stamp, Result<AssetMeta, String>)>,
    redirect_stamps: BTreeMap<String, Stamp>,
    /// Who names each asset, hard or soft: the reverse of `hard` and `soft`.
    dependents: BTreeMap<String, Vec<(String, bool)>>,
    by_id: HashMap<AssetId, String>,
}

impl Registry {
    /// An empty registry of `root`; [`Registry::refresh`] fills it.
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            ..Self::default()
        }
    }

    /// A full rebuild: every file read.
    pub fn build(root: &Path) -> Result<Self, String> {
        let mut registry = Self::new(root);
        registry.refresh()?;
        Ok(registry)
    }

    /// The index at `index` brought up to date with `root`, or a full build when there is no
    /// index (or one from another version or another root). The index is not written back.
    pub fn open(root: &Path, index: Option<&Path>) -> Result<Self, String> {
        let mut registry = index
            .and_then(|index| Self::load(root, index))
            .unwrap_or_else(|| Self::new(root));
        registry.refresh()?;
        Ok(registry)
    }

    fn load(root: &Path, index: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(index).ok()?;
        let index: Index = ron::from_str(&text).ok()?;
        if index.version != INDEX_VERSION {
            return None;
        }
        let mut registry = Self::new(root);
        registry.assets = index.assets;
        registry.side_cars = index.side_cars;
        registry.cooked = index.cooked;
        for (path, (stamp, redirect)) in index.redirects {
            registry.redirect_stamps.insert(path.clone(), stamp);
            registry.redirects.insert(path, redirect);
        }
        Some(registry)
    }

    /// Writes the index, through a temporary file so a reader never sees half of one.
    pub fn save(&self, index: &Path) -> Result<(), String> {
        let data = Index {
            version: INDEX_VERSION,
            assets: self.assets.clone(),
            side_cars: self.side_cars.clone(),
            redirects: self
                .redirects
                .iter()
                .map(|(path, redirect)| {
                    let stamp = self.redirect_stamps.get(path).copied().unwrap_or_default();
                    (path.clone(), (stamp, redirect.clone()))
                })
                .collect(),
            cooked: self.cooked.clone(),
        };
        let text = ron::to_string(&data).map_err(|e| e.to_string())?;
        write_atomically(index, text.as_bytes())
    }

    /// Brings the registry up to date with the disk. Reads only what changed.
    pub fn refresh(&mut self) -> Result<Changes, String> {
        let files =
            walk(&self.root).map_err(|e| format!("cannot list `{}`: {e}", self.root.display()))?;
        let mut changes = Changes::default();

        // Side-cars and redirects first: an asset's record depends on its side-car.
        let mut side_cars = BTreeMap::new();
        let mut redirects = BTreeMap::new();
        let mut assets = Vec::new();
        for (name, path, stamp) in files {
            if let Some(owner) = name.strip_suffix(META_SUFFIX) {
                let entry = match self.side_cars.get(owner) {
                    Some((old, meta)) if *old == stamp => (stamp, meta.clone()),
                    _ => (
                        stamp,
                        std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|text| AssetMeta::parse(&text)),
                    ),
                };
                side_cars.insert(owner.to_owned(), entry);
            } else if let Some(from) = name.strip_suffix(REDIRECT_SUFFIX) {
                let redirect = match (self.redirect_stamps.get(from), self.redirects.get(from)) {
                    (Some(old), Some(redirect)) if *old == stamp => redirect.clone(),
                    _ => {
                        changes.redirects = true;
                        std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            .and_then(|text| Redirect::parse(&text))
                    }
                };
                redirects.insert(from.to_owned(), (stamp, redirect));
            } else {
                assets.push((name, path, stamp));
            }
        }
        if redirects.len() != self.redirects.len() {
            changes.redirects = true;
        }
        self.redirect_stamps = redirects
            .iter()
            .map(|(k, (s, _))| (k.clone(), *s))
            .collect();
        self.redirects = redirects.into_iter().map(|(k, (_, r))| (k, r)).collect();

        let mut stale = Vec::new();
        let mut seen = HashSet::new();
        for (name, path, stamp) in assets {
            seen.insert(name.clone());
            let meta_stamp = side_cars.get(&name).map(|(stamp, _)| *stamp);
            let side_car_changed = self.side_cars.get(&name).map(|(s, _)| *s) != meta_stamp;
            match self.assets.get(&name) {
                Some(record) if record.stamp == stamp && !side_car_changed => {}
                Some(_) => {
                    changes.changed.push(name.clone());
                    stale.push((name, path, stamp, meta_stamp));
                }
                None => {
                    changes.added.push(name.clone());
                    stale.push((name, path, stamp, meta_stamp));
                }
            }
        }
        let gone: Vec<String> = self
            .assets
            .keys()
            .filter(|name| !seen.contains(*name))
            .cloned()
            .collect();
        for name in gone {
            self.assets.remove(&name);
            self.cooked.remove(&name);
            changes.removed.push(name);
        }
        self.side_cars = side_cars;

        let side_cars = &self.side_cars;
        let read = ackee_core::tasks::par_map(stale, |(name, path, stamp, meta_stamp)| {
            read_record(&name, &path, stamp, meta_stamp, side_cars.get(&name))
        });
        for record in read {
            let record = record?;
            self.assets.insert(record.path.clone(), record);
        }
        self.resolve();
        Ok(changes)
    }

    /// Works out what each record says about the rest of the project: its id (stored, derived
    /// or a duplicate's), its dependencies against the files that exist now, and its licence
    /// from the `LICENSES.md` above it.
    fn resolve(&mut self) {
        let names: HashSet<String> = self.assets.keys().cloned().collect();
        // Side-cars, by owner: `robot.gltf.model.ron` belongs to `robot.gltf`.
        let mut side_cars: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for name in &names {
            if let Some(owner) = owner_of(name, |name| names.contains(name)) {
                side_cars.entry(owner).or_default().push(name.clone());
            }
        }
        let licences = LicenceFiles::read(&self.root, &names);
        let implied = implied_dependencies(&self.assets);
        let mut claimed: HashMap<AssetId, String> = HashMap::new();
        for record in self.assets.values_mut() {
            let mut hard = BTreeSet::new();
            let mut soft = BTreeSet::new();
            let softly = facts::refers_softly(&record.kind);
            for quoted in &record.quoted {
                if let Some(target) = refs::candidates(&record.path, &quoted.text)
                    .into_iter()
                    .find(|candidate| names.contains(candidate))
                    && target != record.path
                {
                    if softly {
                        soft.insert(target);
                    } else {
                        hard.insert(target);
                    }
                }
            }
            for side_car in side_cars.get(&record.path).into_iter().flatten() {
                hard.insert(side_car.clone());
            }
            for file in implied.get(&record.path).into_iter().flatten() {
                hard.insert(file.clone());
            }
            soft.retain(|name| !hard.contains(name));
            record.hard = hard.into_iter().collect();
            record.soft = soft.into_iter().collect();

            record.tags.clone_from(&record.meta.tags);
            record.refs.clone_from(&record.meta.refs);
            let row = licences.row_for(&record.path);
            record.credited = row.is_some();
            record.licence = record
                .meta
                .licence
                .clone()
                .or_else(|| row.and_then(|row| row.licence.clone()));
            record.source = record
                .meta
                .source
                .clone()
                .or_else(|| row.and_then(|row| row.source.clone()));

            record.duplicate_of = None;
            match record.meta.id {
                Some(id) => match claimed.get(&id) {
                    // Paths are visited in order, so the first holds it, as a rebuild would.
                    Some(first) => {
                        record.duplicate_of = Some(first.clone());
                        record.id = AssetId::derived(&record.path);
                        record.id_stored = false;
                    }
                    None => {
                        claimed.insert(id, record.path.clone());
                        record.id = id;
                        record.id_stored = true;
                    }
                },
                None => {
                    record.id = AssetId::derived(&record.path);
                    record.id_stored = false;
                }
            }
        }
        // A derived id that a stored one already holds would make two assets one; the stored
        // id wins and the derived one is salted with the path's own hash until it is free.
        let stored: HashSet<AssetId> = claimed.keys().copied().collect();
        for record in self.assets.values_mut() {
            if !record.id_stored && stored.contains(&record.id) {
                record.id = AssetId::derived(&format!("{}\0{}", record.path, record.hash));
            }
        }
        self.by_id = self
            .assets
            .values()
            .map(|record| (record.id, record.path.clone()))
            .collect();
        self.dependents.clear();
        for record in self.assets.values() {
            for target in &record.hard {
                self.dependents
                    .entry(target.clone())
                    .or_default()
                    .push((record.path.clone(), true));
            }
            for target in &record.soft {
                self.dependents
                    .entry(target.clone())
                    .or_default()
                    .push((record.path.clone(), false));
            }
        }
    }

    pub fn get(&self, path: &str) -> Option<&AssetRecord> {
        self.assets.get(path)
    }

    pub fn by_id(&self, id: AssetId) -> Option<&AssetRecord> {
        self.by_id.get(&id).and_then(|path| self.assets.get(path))
    }

    /// What `path` names now: an asset, an asset it was renamed to, or nothing.
    pub fn resolve_path(&self, path: &str) -> Resolution {
        if self.assets.contains_key(path) {
            return Resolution::Asset(path.to_owned());
        }
        let mut at = path.to_owned();
        let mut visited = HashSet::new();
        for _ in 0..MAX_REDIRECTS {
            let Some(Ok(redirect)) = self.redirects.get(&at) else {
                break;
            };
            if !visited.insert(at.clone()) {
                break;
            }
            at.clone_from(&redirect.to);
            if self.assets.contains_key(&at) {
                return Resolution::Redirected { to: at };
            }
        }
        Resolution::Missing
    }

    /// The assets matching `query`, in path order.
    pub fn find(&self, query: &Query) -> Vec<&AssetRecord> {
        let words: Vec<String> = query
            .text
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let kinds: Vec<String> = query.kinds.iter().map(|k| k.to_lowercase()).collect();
        let licences: Vec<String> = query.licences.iter().map(|l| l.to_lowercase()).collect();
        let folder = query
            .folder
            .as_deref()
            .map(|f| f.trim_matches('/'))
            .filter(|f| !f.is_empty());
        self.assets
            .values()
            .filter(|record| {
                let path = record.path.to_lowercase();
                words.iter().all(|w| path.contains(w.as_str()))
                    && (kinds.is_empty() || kinds.contains(&record.kind.to_lowercase()))
                    && query.tags.iter().all(|tag| record.tags.contains(tag))
                    && (licences.is_empty()
                        || match &record.licence {
                            Some(licence) => licences.contains(&licence.to_lowercase()),
                            None => licences.iter().any(|l| l == "none"),
                        })
                    && folder.is_none_or(|f| record.path.starts_with(&format!("{f}/")))
            })
            .collect()
    }

    /// The assets `path` names directly, hard then soft, each with whether it is hard.
    pub fn references(&self, path: &str) -> Vec<(String, bool)> {
        self.assets.get(path).map_or_else(Vec::new, |record| {
            record
                .hard
                .iter()
                .map(|p| (p.clone(), true))
                .chain(record.soft.iter().map(|p| (p.clone(), false)))
                .collect()
        })
    }

    /// The assets that name `path` directly, each with whether the reference is hard.
    pub fn dependents(&self, path: &str) -> Vec<(String, bool)> {
        self.dependents.get(path).cloned().unwrap_or_default()
    }

    /// Everything `path` reaches through references (soft ones too with `soft`), breadth
    /// first, itself left out.
    pub fn closure(&self, path: &str, soft: bool) -> Vec<String> {
        self.walk_from(path, |name| {
            self.assets.get(name).map_or_else(Vec::new, |record| {
                let mut next = record.hard.clone();
                if soft {
                    next.extend(record.soft.iter().cloned());
                }
                next
            })
        })
    }

    /// Everything that reaches `path`, breadth first, itself left out: what would have to be
    /// looked at again if it changed.
    pub fn dependents_closure(&self, path: &str) -> Vec<String> {
        self.walk_from(path, |name| {
            self.dependents(name).into_iter().map(|(p, _)| p).collect()
        })
    }

    fn walk_from(&self, start: &str, next: impl Fn(&str) -> Vec<String>) -> Vec<String> {
        let mut seen = HashSet::from([start.to_owned()]);
        let mut queue = VecDeque::from([start.to_owned()]);
        let mut out = Vec::new();
        while let Some(name) = queue.pop_front() {
            for item in next(&name) {
                if seen.insert(item.clone()) {
                    out.push(item.clone());
                    queue.push_back(item);
                }
            }
        }
        out
    }

    /// Assets nothing reaches: not from a scene, an input map or recording, a graph, a
    /// document, the project's strings and tags, the names in `extra_roots` (the project's
    /// `[game]` files and the paths its code names), nor a redirect's target.
    ///
    /// A root with `*` in it (code that builds a path, `format!("sounds/{name}.wav")`, as
    /// [`crate::ops::code_references`] gives it) reaches every asset it matches.
    pub fn unused(&self, extra_roots: &BTreeSet<String>) -> Vec<String> {
        let patterns: Vec<&String> = extra_roots.iter().filter(|r| r.contains('*')).collect();
        let is_root = |record: &AssetRecord| {
            matches!(
                record.kind.as_str(),
                "Scene" | "Input map" | "Input recording" | "Graph" | "Document"
            ) || record.path.starts_with("strings/")
                || record.path == "tags.ron"
                || extra_roots.contains(&record.path)
                || patterns.iter().any(|pattern| glob(pattern, &record.path))
        };
        let mut reached: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<String> = VecDeque::new();
        for record in self.assets.values().filter(|r| is_root(r)) {
            if reached.insert(record.path.clone()) {
                queue.push_back(record.path.clone());
            }
        }
        for redirect in self.redirects.values().flatten() {
            if reached.insert(redirect.to.clone()) {
                queue.push_back(redirect.to.clone());
            }
        }
        while let Some(name) = queue.pop_front() {
            if let Some(record) = self.assets.get(&name) {
                for next in record.dependencies() {
                    if reached.insert(next.clone()) {
                        queue.push_back(next.clone());
                    }
                }
            }
        }
        // A side-car is used if its owner is, which the owner's hard references already say.
        self.assets
            .keys()
            .filter(|name| !reached.contains(*name))
            .cloned()
            .collect()
    }

    /// An asset's own cooked bytes and video memory, and whether a cook measured them.
    pub fn own_size(&self, path: &str) -> Option<(u64, u64, bool)> {
        let record = self.assets.get(path)?;
        Some(match self.cooked.get(path) {
            Some(cooked) if cooked.hash == record.hash => (cooked.bytes, cooked.video_memory, true),
            _ => (
                record.disk_size,
                facts::estimated_video_memory(&record.facts),
                false,
            ),
        })
    }

    /// The size map under `path`: it and everything it needs to load, each asset counted once,
    /// under the first asset that reaches it.
    pub fn size_map(&self, path: &str) -> Option<SizeNode> {
        self.assets.get(path)?;
        // The tree breadth first, so an asset sits under the nearest asset that needs it.
        let mut parent_of: BTreeMap<String, String> = BTreeMap::new();
        let mut order = vec![path.to_owned()];
        let mut seen = HashSet::from([path.to_owned()]);
        let mut queue = VecDeque::from([path.to_owned()]);
        while let Some(name) = queue.pop_front() {
            for next in self.assets.get(&name).map_or(&[][..], |r| &r.hard[..]) {
                if seen.insert(next.clone()) {
                    parent_of.insert(next.clone(), name.clone());
                    order.push(next.clone());
                    queue.push_back(next.clone());
                }
            }
        }
        let mut nodes: BTreeMap<String, SizeNode> = BTreeMap::new();
        for name in order.iter().rev() {
            let record = &self.assets[name];
            let (cooked, video, measured) = self.own_size(name).expect("a record");
            let mut children: Vec<SizeNode> = parent_of
                .iter()
                .filter(|(_, parent)| *parent == name)
                .filter_map(|(child, _)| nodes.remove(child))
                .collect();
            children.sort_by(|a, b| {
                (b.total_video_memory, b.total_cooked_bytes, &a.path).cmp(&(
                    a.total_video_memory,
                    a.total_cooked_bytes,
                    &b.path,
                ))
            });
            let node = SizeNode {
                path: name.clone(),
                kind: record.kind.clone(),
                cooked_bytes: cooked,
                video_memory: video,
                measured,
                total_cooked_bytes: cooked
                    + children.iter().map(|c| c.total_cooked_bytes).sum::<u64>(),
                total_video_memory: video
                    + children.iter().map(|c| c.total_video_memory).sum::<u64>(),
                children,
            };
            nodes.insert(name.clone(), node);
        }
        nodes.remove(path)
    }

    /// Records what a cook measured for an asset.
    pub fn record_cook(&mut self, path: &str, bytes: u64, video_memory: u64) {
        if let Some(record) = self.assets.get(path) {
            self.cooked.insert(
                path.to_owned(),
                CookedSize {
                    hash: record.hash.clone(),
                    bytes,
                    video_memory,
                },
            );
        }
    }

    /// The asset a side-car belongs to.
    pub fn owner(&self, path: &str) -> Option<String> {
        owner_of(path, |name| self.assets.contains_key(name))
    }

    /// Every tag in use, sorted.
    pub fn tags(&self) -> Vec<String> {
        let tags: BTreeSet<&String> = self.assets.values().flat_map(|r| &r.tags).collect();
        tags.into_iter().cloned().collect()
    }

    /// Every licence in use, sorted.
    pub fn licences(&self) -> Vec<String> {
        let licences: BTreeSet<&String> = self
            .assets
            .values()
            .filter_map(|r| r.licence.as_ref())
            .collect();
        licences.into_iter().cloned().collect()
    }

    /// Every type in use, sorted.
    pub fn kinds(&self) -> Vec<String> {
        let kinds: BTreeSet<&String> = self.assets.values().map(|r| &r.kind).collect();
        kinds.into_iter().cloned().collect()
    }

    /// The absolute path of an asset name.
    pub fn path_of(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }
}

/// What an asset loads by a name it builds rather than one it quotes: a terrain manifest's tiles
/// (`<stem>_tiles/`) and its baked sky exposure (`<stem>.expo`), and a character's side-cars
/// (`<stem>.shapes.ron`, `<stem>.lods.ron`, `<stem>.cloth.ron`).
fn implied_dependencies(assets: &BTreeMap<String, AssetRecord>) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in assets.keys() {
        if let Some(stem) = name.strip_suffix(".terrain.ron") {
            let tiles = format!("{stem}_tiles/");
            let mut files: Vec<String> = assets
                .range(tiles.clone()..)
                .take_while(|(path, _)| path.starts_with(&tiles))
                .map(|(path, _)| path.clone())
                .collect();
            let exposure = format!("{stem}.expo");
            if assets.contains_key(&exposure) {
                files.push(exposure);
            }
            out.insert(name.clone(), files);
        } else if let Some(stem) = name.strip_suffix(".character.ron") {
            let files = [".shapes.ron", ".lods.ron", ".cloth.ron"]
                .iter()
                .map(|suffix| format!("{stem}{suffix}"))
                .filter(|file| assets.contains_key(file))
                .collect();
            out.insert(name.clone(), files);
        }
    }
    out
}

/// The asset a side-car belongs to: the longest proper prefix of its name, cut at a dot, that
/// is an asset (`robot.gltf.model.ron` is `robot.gltf`'s).
fn owner_of(name: &str, is_asset: impl Fn(&str) -> bool) -> Option<String> {
    let file_start = name.rfind('/').map_or(0, |slash| slash + 1);
    name[file_start..]
        .match_indices('.')
        .map(|(dot, _)| &name[..file_start + dot])
        // An owner has an extension of its own: `brick.png` owns `brick.png.texture.ron`.
        .filter(|prefix| prefix[file_start..].contains('.'))
        .rev()
        .find(|prefix| is_asset(prefix))
        .map(str::to_owned)
}

/// Reads one asset's record.
fn read_record(
    name: &str,
    path: &Path,
    stamp: Stamp,
    meta_stamp: Option<Stamp>,
    side_car: Option<&(Stamp, Result<AssetMeta, String>)>,
) -> Result<AssetRecord, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read `{name}`: {e}"))?;
    let body = if meta::keeps_header(name) {
        meta::strip_header(&bytes)
    } else {
        &bytes[..]
    };
    let text = (facts::is_text_type(name) && stamp.size <= MAX_TEXT)
        .then(|| std::str::from_utf8(&bytes).ok())
        .flatten();
    let mut meta_error = None;
    let meta = if meta::keeps_header(name) {
        match text.map(meta::read_header) {
            Some(Ok(meta)) => meta.unwrap_or_default(),
            Some(Err(error)) => {
                meta_error = Some(error);
                AssetMeta::default()
            }
            None => AssetMeta::default(),
        }
    } else {
        match side_car {
            Some((_, Ok(meta))) => meta.clone(),
            Some((_, Err(error))) => {
                meta_error = Some(format!(
                    "its `{META_SUFFIX}` side-car does not read: {error}"
                ));
                AssetMeta::default()
            }
            None => AssetMeta::default(),
        }
    };
    let header_len = text.map_or(0, |t| meta::header_len(t.as_bytes()));
    let body_text = text.map(|t| &t[header_len..]);
    // Lines as the file has them, header included, so a message names the line an editor
    // shows.
    let header_lines = text.map_or(0, |t| t[..header_len].matches('\n').count() as u32);
    let mut quoted = body_text.map(refs::quoted_strings).unwrap_or_default();
    for q in &mut quoted {
        q.line += header_lines;
    }
    // Only what could be a file: it has an extension.
    quoted.retain(|q| q.text.contains('.') && !q.text.ends_with('.'));
    let kind = facts::asset_type(name, body_text);
    let facts = facts::read_facts(name, body);
    if name.ends_with(".glb") {
        // A `.glb`'s references are in its JSON chunk.
        if let Some(json) = glb_json(&bytes) {
            quoted = refs::quoted_strings(json);
            quoted.retain(|q| q.text.contains('.') && !q.text.ends_with('.'));
        }
    }
    Ok(AssetRecord {
        path: name.to_owned(),
        id: AssetId::derived(name),
        id_stored: false,
        duplicate_of: None,
        kind: kind.to_owned(),
        tags: Vec::new(),
        licence: None,
        source: None,
        credited: false,
        hard: Vec::new(),
        soft: Vec::new(),
        refs: BTreeMap::new(),
        disk_size: stamp.size,
        hash: content_hash(body),
        facts,
        quoted,
        meta_error,
        stamp,
        meta_stamp,
        meta,
    })
}

fn glb_json(bytes: &[u8]) -> Option<&str> {
    if bytes.len() < 20 || &bytes[..4] != b"glTF" {
        return None;
    }
    let len = u32::from_le_bytes(bytes[12..16].try_into().ok()?) as usize;
    std::str::from_utf8(bytes.get(20..20 + len)?).ok()
}

/// Every file under `root`, as (name, path, stamp), in name order: hidden files and folders
/// and the root's `saves` folder left out, as the cook leaves them.
pub fn walk(root: &Path) -> std::io::Result<Vec<(String, PathBuf, Stamp)>> {
    let mut out = Vec::new();
    walk_into(root, root, &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

fn walk_into(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf, Stamp)>,
) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if file_name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if dir == root && file_name == "saves" {
                continue;
            }
            walk_into(root, &path, out)?;
        } else if kind.is_file() {
            let name = name_of(root, &path);
            out.push((name, path, Stamp::of(&entry.metadata()?)));
        }
    }
    Ok(())
}

/// An absolute path as an asset name: relative to `root`, forward slashes.
pub fn name_of(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Writes a file through a temporary one beside it and a rename.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create `{}`: {e}", parent.display()))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", std::process::id()));
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, bytes)
        .map_err(|e| format!("cannot write `{}`: {e}", temporary.display()))?;
    std::fs::rename(&temporary, path).map_err(|e| {
        let _ = std::fs::remove_file(&temporary);
        format!("cannot write `{}`: {e}", path.display())
    })
}

/// One `LICENSES.md` row.
#[derive(Debug, Clone, Default)]
struct LicenceRow {
    licence: Option<String>,
    source: Option<String>,
}

/// The project's `LICENSES.md` files, by folder.
struct LicenceFiles {
    /// Folder (asset name, `""` for the root) to its rows: the cell that names files, and the
    /// row.
    folders: BTreeMap<String, Vec<(String, LicenceRow)>>,
}

impl LicenceFiles {
    fn read(root: &Path, names: &HashSet<String>) -> Self {
        let mut folders = BTreeMap::new();
        for name in names {
            let file_name = name.rsplit('/').next().unwrap_or(name);
            if file_name != LICENCE_FILE {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(root.join(name)) else {
                continue;
            };
            let rows = text
                .lines()
                .filter(|line| line.trim_start().starts_with('|'))
                .filter_map(|line| {
                    let cells: Vec<&str> = line.trim().trim_matches('|').split('|').collect();
                    let first = cells.first()?.trim();
                    if first.is_empty() || first.starts_with("---") || first == "File" {
                        return None;
                    }
                    let what = cells[1..].join("|");
                    Some((
                        first.trim_matches('`').to_owned(),
                        LicenceRow {
                            licence: licence_in(&what),
                            source: source_in(&what),
                        },
                    ))
                })
                .collect();
            folders.insert(refs::folder_of(name).to_owned(), rows);
        }
        Self { folders }
    }

    /// The row that names `path` in the first `LICENSES.md` on the way up from its folder.
    fn row_for(&self, path: &str) -> Option<&LicenceRow> {
        let mut folder = refs::folder_of(path);
        loop {
            if let Some(rows) = self.folders.get(folder) {
                let relative = match folder.is_empty() {
                    true => path,
                    false => &path[folder.len() + 1..],
                };
                let file_name = path.rsplit('/').next().unwrap_or(path);
                return rows
                    .iter()
                    .find(|(cell, _)| {
                        cell.split(['`', ','])
                            .map(str::trim)
                            .filter(|c| !c.is_empty())
                            .any(|c| c == relative || c == file_name || glob(c, relative))
                    })
                    .map(|(_, row)| row);
            }
            if folder.is_empty() {
                return None;
            }
            folder = refs::folder_of(folder);
        }
    }
}

/// `Licence: CC0-1.0.` in a row, as the import dialog writes it.
fn licence_in(text: &str) -> Option<String> {
    let at = text.find("Licence:").or_else(|| text.find("License:"))?;
    let rest = text[at..].split_once(':')?.1.trim();
    // A sentence ends at ". ", which an SPDX id (`CC0-1.0`) never holds.
    let licence: String = rest
        .split(". ")
        .next()?
        .split(['|', '\n'])
        .next()?
        .trim()
        .trim_end_matches('.')
        .trim()
        .to_owned();
    (!licence.is_empty()).then_some(licence)
}

/// `From <https://...>.` in a row.
fn source_in(text: &str) -> Option<String> {
    let at = text.find("<http")?;
    let end = text[at..].find('>')?;
    Some(text[at + 1..at + end].to_owned())
}

/// `*` matches any run of characters within a file name.
pub fn glob(pattern: &str, text: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == text;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let mut rest = text;
    for (index, part) in parts.iter().enumerate() {
        if index == 0 {
            let Some(after) = rest.strip_prefix(part) else {
                return false;
            };
            rest = after;
        } else if index == parts.len() - 1 {
            return rest.ends_with(part) && !rest[..rest.len() - part.len()].contains('/');
        } else {
            let Some(at) = rest.find(part) else {
                return false;
            };
            if rest[..at].contains('/') {
                return false;
            }
            rest = &rest[at + part.len()..];
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn side_cars_belong_to_the_longest_asset_prefix() {
        let names: HashSet<String> = ["m/robot.gltf", "m/robot.gltf.model.ron", "m/robot"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            owner_of("m/robot.gltf.model.ron", |name| names.contains(name)).as_deref(),
            Some("m/robot.gltf")
        );
        assert_eq!(owner_of("m/robot.gltf", |name| names.contains(name)), None);
    }

    #[test]
    fn licence_rows_give_licence_and_source() {
        let row = "Imported from `rock.zip`. By Rob. Licence: CC0-1.0. From <https://polyhaven.com/a/rock>. ";
        assert_eq!(licence_in(row).as_deref(), Some("CC0-1.0"));
        assert_eq!(
            source_in(row).as_deref(),
            Some("https://polyhaven.com/a/rock")
        );
        assert!(glob("sounds/*.wav", "sounds/jump.wav"));
        assert!(!glob("sounds/*.wav", "sounds/a/jump.wav"));
        assert!(glob("t_*", "t_brick.png"));
    }
}
